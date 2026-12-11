//! The MCP tools. Each one is a thin call to the ComfyUI API client or the download queue.
//! A failure the caller can act on is a tool result with `isError`, never a protocol error.

use std::time::Duration;

use application::acquisition::{DownloadInput, DownloadMode};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use contracts::v1::DownloadResponse;
use domain::{acquisition::Category, comfy_runtime::RuntimeState};
use infrastructure::{comfy_api::ComfyApiError, download_queue::QueueError};
use reqwest::Url;
use rmcp::{
    RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock},
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::{
    sync::watch,
    time::{Instant, sleep},
};

use super::Mcp;
use crate::http::downloads::{self, present};

const CLIENT_ID: &str = "vjump-manager-mcp";
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const MAX_WAIT_SECONDS: u32 = 50;
const DEFAULT_NODE_LIMIT: usize = 200;
/// Largest image sent inline to the client; anything bigger is described and linked instead.
const MAX_INLINE_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_UPLOAD_BYTES: usize = 10 * 1024 * 1024;
const IMAGE_PREVIEW: &str = "webp;90";
const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

#[derive(Debug, Deserialize, JsonSchema)]
struct NodeTypesArgs {
    /// Case-insensitive text the node type name must contain.
    query: Option<String>,
    /// Most names to return. Defaults to 200.
    limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct NodeInfoArgs {
    /// Node class name, for example `KSampler`.
    class: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ModelsArgs {
    /// A model folder such as `checkpoints`. Omit it to list the folders.
    folder: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct QueuePromptArgs {
    /// The workflow in ComfyUI API format (exported with "Save (API Format)"): an object
    /// keyed by node id, each node having `class_type` and `inputs`. UI-format workflows
    /// are not accepted.
    workflow: Map<String, Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct JobArgs {
    /// The `prompt_id` returned by `queue_prompt`.
    prompt_id: String,
    /// Seconds to wait for the job to finish, at most 50. Defaults to 0 (no wait).
    wait_seconds: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct OutputArgs {
    /// File name from the job outputs.
    filename: String,
    /// Subfolder from the job outputs. Defaults to none.
    subfolder: Option<String>,
    /// `output` (default), `input` or `temp`.
    #[serde(rename = "type")]
    #[schemars(rename = "type")]
    kind: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct UploadArgs {
    /// File name to store in the ComfyUI input folder, for example `photo.png`.
    filename: String,
    /// The file content, base64-encoded. At most 10 MiB once decoded.
    data_base64: String,
    /// Replace a file of the same name. Defaults to false.
    overwrite: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FreeArgs {
    /// Also unload the loaded models. Defaults to true.
    unload_models: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct DownloadArgs {
    /// A CivitAI, Hugging Face, Google Drive or direct HTTP(S) URL.
    url: String,
    /// Model folder to save into, for example `checkpoints` or `loras`.
    category: String,
    /// File name to save as. Defaults to the provider's name.
    name: Option<String>,
}

#[derive(Clone)]
pub(super) struct ComfyTools {
    state: Mcp,
    tool_router: ToolRouter<Self>,
}

impl ComfyTools {
    pub(super) fn new(state: Mcp) -> Self {
        Self {
            state,
            tool_router: Self::tool_router(),
        }
    }

    /// Whether ComfyUI should answer. An external ComfyUI (started outside the manager)
    /// answers on the port too.
    fn ready(&self) -> Result<(), CallToolResult> {
        match (self.state.runtime)() {
            RuntimeState::Running | RuntimeState::External => Ok(()),
            state => Err(text_error(format!("ComfyUI is {}.", state.as_str()))),
        }
    }

    /// A job that is in the history has finished, successfully or not.
    fn finished(prompt_id: &str, entry: &Value) -> Value {
        let status = entry.pointer("/status/status_str").and_then(Value::as_str);
        let mut job = json!({
            "prompt_id": prompt_id,
            "status": if status == Some("error") { "error" } else { "done" },
            "outputs": output_files(entry),
        });
        if status == Some("error") {
            job["messages"] = entry
                .pointer("/status/messages")
                .cloned()
                .unwrap_or(Value::Null);
        }
        job
    }

    fn view_url(&self, filename: &str, subfolder: &str, kind: &str) -> Option<String> {
        let base = (self.state.comfy_url)()?;
        let mut url = Url::parse(&format!("{}/view", base.trim_end_matches('/'))).ok()?;
        url.query_pairs_mut()
            .append_pair("filename", filename)
            .append_pair("subfolder", subfolder)
            .append_pair("type", kind);
        Some(url.into())
    }
}

#[tool_router]
impl ComfyTools {
    #[tool(
        description = "Report whether ComfyUI is running, its system stats (GPU, VRAM, versions) and how many jobs are running or pending."
    )]
    async fn get_status(&self) -> Result<CallToolResult, CallToolResult> {
        let state = (self.state.runtime)();
        if self.ready().is_err() {
            return Ok(json_result(json!({ "state": state.as_str() })));
        }
        let stats = self.state.comfy.system_stats().await.map_err(api_error)?;
        let queue = self.state.comfy.queue().await.map_err(api_error)?;
        Ok(json_result(json!({
            "state": state.as_str(),
            "system_stats": stats,
            "queue": {
                "running": array_len(&queue, "queue_running"),
                "pending": array_len(&queue, "queue_pending"),
            },
        })))
    }

    #[tool(
        description = "List the node type names this ComfyUI can run, optionally filtered by a case-insensitive substring. Use get_node_info for a node's inputs and outputs."
    )]
    async fn list_node_types(
        &self,
        Parameters(args): Parameters<NodeTypesArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        let info = self.state.comfy.object_info().await.map_err(api_error)?;
        let query = args.query.unwrap_or_default().to_lowercase();
        let mut names: Vec<&str> = info
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
            .map(String::as_str)
            .filter(|name| name.to_lowercase().contains(&query))
            .collect();
        names.sort_unstable();
        let total = names.len();
        names.truncate(
            args.limit
                .map_or(DEFAULT_NODE_LIMIT, |limit| limit as usize),
        );
        Ok(json_result(json!({
            "total_matches": total,
            "returned": names.len(),
            "node_types": names,
        })))
    }

    #[tool(
        description = "Describe one node type: its inputs (required and optional, with allowed values), outputs and category. Needed to write a correct ComfyUI API-format workflow."
    )]
    async fn get_node_info(
        &self,
        Parameters(args): Parameters<NodeInfoArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        let info = self
            .state
            .comfy
            .object_info_class(&args.class)
            .await
            .map_err(api_error)?;
        match info.get(&args.class) {
            Some(node) => Ok(json_result(node.clone())),
            None => Err(text_error(format!("Unknown node type {}.", args.class))),
        }
    }

    #[tool(
        description = "List the model folders (no argument) or the model files in one folder, such as checkpoints, loras or vae."
    )]
    async fn list_models(
        &self,
        Parameters(args): Parameters<ModelsArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        let models = match args.folder {
            None => self.state.comfy.models().await,
            Some(folder) => self.state.comfy.models_in(&folder).await,
        };
        match models {
            Ok(models) => Ok(json_result(models)),
            Err(ComfyApiError::Status { status: 404, .. }) => {
                Err(text_error("Unknown model folder."))
            }
            Err(error) => Err(api_error(error)),
        }
    }

    #[tool(
        description = "Queue a workflow for execution. The workflow must be in ComfyUI API format (\"Save (API Format)\"), not UI format. Returns a prompt_id for get_job, or the node errors if ComfyUI rejects the workflow."
    )]
    async fn queue_prompt(
        &self,
        Parameters(args): Parameters<QueuePromptArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        let queued = self
            .state
            .comfy
            .queue_prompt(Value::Object(args.workflow), CLIENT_ID)
            .await;
        match queued {
            Ok(queued) => match queued.get("prompt_id") {
                Some(prompt_id) => Ok(json_result(json!({ "prompt_id": prompt_id }))),
                None => Err(api_error(ComfyApiError::Invalid)),
            },
            Err(ComfyApiError::Rejected(body)) => {
                Err(text_error(format!("ComfyUI rejected the workflow: {body}")))
            }
            Err(error) => Err(api_error(error)),
        }
    }

    #[tool(
        description = "Get the state of a queued workflow: status is queued, running, done, error or not_found, plus its output files when done. Set wait_seconds (at most 50) to wait for it to finish."
    )]
    async fn get_job(
        &self,
        Parameters(args): Parameters<JobArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        let id = args.prompt_id.as_str();
        let wait = args.wait_seconds.unwrap_or(0).min(MAX_WAIT_SECONDS);
        let deadline = Instant::now() + Duration::from_secs(u64::from(wait));
        loop {
            let history = self.state.comfy.history(id).await.map_err(api_error)?;
            if let Some(entry) = history.get(id) {
                return Ok(json_result(Self::finished(id, entry)));
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::select! {
                () = sleep(POLL_INTERVAL) => {}
                () = stopped(self.state.stop.clone()) => break,
                () = context.ct.cancelled() => break,
            }
        }
        let queue = self.state.comfy.queue().await.map_err(api_error)?;
        let status = if in_queue(&queue, "queue_running", id) {
            "running"
        } else if in_queue(&queue, "queue_pending", id) {
            "queued"
        } else {
            // It may have finished between the history read and the queue read.
            let history = self.state.comfy.history(id).await.map_err(api_error)?;
            if let Some(entry) = history.get(id) {
                return Ok(json_result(Self::finished(id, entry)));
            }
            "not_found"
        };
        Ok(json_result(json!({ "prompt_id": id, "status": status })))
    }

    #[tool(
        description = "Fetch one output file of a finished job. An image up to 4 MiB is returned as an image (re-encoded as WebP); anything else is described with its public ComfyUI URL."
    )]
    async fn get_output(
        &self,
        Parameters(args): Parameters<OutputArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        let subfolder = args.subfolder.unwrap_or_default();
        let kind = args.kind.unwrap_or_else(|| "output".to_owned());
        if !matches!(kind.as_str(), "output" | "input" | "temp") {
            return Err(text_error("type must be output, input or temp."));
        }
        let mut file = json!({
            "filename": args.filename,
            "subfolder": subfolder,
            "type": kind,
        });
        if is_image(&args.filename) {
            let viewed = self
                .state
                .comfy
                .view(
                    &args.filename,
                    &subfolder,
                    &kind,
                    Some(IMAGE_PREVIEW),
                    MAX_INLINE_IMAGE_BYTES,
                )
                .await;
            match viewed {
                Ok((bytes, content_type)) => {
                    let mime = content_type.split(';').next().unwrap_or_default().trim();
                    if mime.starts_with("image/") {
                        file["mime_type"] = mime.into();
                        file["size_bytes"] = bytes.len().into();
                        return Ok(CallToolResult::success(vec![
                            ContentBlock::text(file.to_string()),
                            ContentBlock::image(STANDARD.encode(&bytes), mime),
                        ]));
                    }
                }
                Err(ComfyApiError::TooLarge { .. }) => {
                    file["note"] = "The image is larger than 4 MiB; open the URL instead.".into();
                }
                Err(error) => return Err(api_error(error)),
            }
        }
        if let Some(url) = self.view_url(&args.filename, &subfolder, &kind) {
            file["url"] = url.into();
        }
        Ok(json_result(file))
    }

    #[tool(
        description = "Upload an image into the ComfyUI input folder so a workflow can load it (LoadImage). The content is base64, at most 10 MiB decoded. Returns the stored name, subfolder and type."
    )]
    async fn upload_image(
        &self,
        Parameters(args): Parameters<UploadArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        if args.filename.is_empty() || args.filename.contains(['/', '\\']) {
            return Err(text_error(
                "filename must be a plain file name without folders.",
            ));
        }
        let Ok(bytes) = STANDARD.decode(args.data_base64.trim()) else {
            return Err(text_error("data_base64 is not valid base64."));
        };
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(text_error("The image is larger than 10 MiB."));
        }
        let stored = self
            .state
            .comfy
            .upload_image(&args.filename, bytes, args.overwrite.unwrap_or(false))
            .await
            .map_err(api_error)?;
        Ok(json_result(stored))
    }

    #[tool(description = "Interrupt the workflow ComfyUI is running now.")]
    async fn interrupt(&self) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        self.state.comfy.interrupt().await.map_err(api_error)?;
        Ok(json_result(json!({ "interrupted": true })))
    }

    #[tool(
        description = "Free GPU and system memory held by ComfyUI, and by default unload the loaded models."
    )]
    async fn free_memory(
        &self,
        Parameters(args): Parameters<FreeArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        self.ready()?;
        let unload_models = args.unload_models.unwrap_or(true);
        self.state
            .comfy
            .free(unload_models, true)
            .await
            .map_err(api_error)?;
        Ok(json_result(
            json!({ "unload_models": unload_models, "free_memory": true }),
        ))
    }

    #[tool(
        description = "Queue a model download into a model folder from a CivitAI, Hugging Face, Google Drive or direct URL. Track it with list_downloads."
    )]
    async fn download_model(
        &self,
        Parameters(args): Parameters<DownloadArgs>,
    ) -> Result<CallToolResult, CallToolResult> {
        let Ok(category) = Category::new(args.category) else {
            return Err(text_error(
                "Use a valid model category, for example checkpoints or loras.",
            ));
        };
        let input = DownloadInput {
            url: args.url,
            name: args.name,
            category,
            on_conflict: None,
        };
        let result = self
            .state
            .downloads
            .enqueue(input, DownloadMode::Custom)
            .await
            .map_err(queue_error)?;
        let (outcome, job) = downloads::submitted(result);
        Ok(json_result(
            serde_json::to_value(DownloadResponse {
                result: outcome,
                job: job.map(present::job),
            })
            .expect("the download response serializes"),
        ))
    }

    #[tool(
        description = "List the model downloads in the queue, newest first, with their state and progress."
    )]
    async fn list_downloads(&self) -> Result<CallToolResult, CallToolResult> {
        let jobs: Vec<_> = self
            .state
            .downloads
            .list()
            .into_iter()
            .map(present::job)
            .collect();
        Ok(json_result(
            serde_json::to_value(jobs).expect("the download jobs serialize"),
        ))
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "vjump-manager",
    instructions = "Drives the ComfyUI instance on this pod. Workflows are ComfyUI API format (\"Save (API Format)\"), not UI format. Typical flow: list_models and get_node_info to learn what exists, queue_prompt, get_job with wait_seconds until it is done, then get_output for each output file."
)]
impl ServerHandler for ComfyTools {}

fn json_result(value: Value) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(value.to_string())])
}

fn text_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

fn api_error(error: ComfyApiError) -> CallToolResult {
    text_error(error.to_string())
}

fn queue_error(error: QueueError) -> CallToolResult {
    text_error(match error {
        QueueError::NameConflict => {
            "A file with that name already exists. Choose another name.".to_owned()
        }
        QueueError::TokenRequired { .. } => {
            "The provider requires a valid token. Save one in the Resource Manager settings, then retry."
                .to_owned()
        }
        other => other.to_string(),
    })
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopped| *stopped).await;
}

fn array_len(queue: &Value, key: &str) -> usize {
    queue.get(key).and_then(Value::as_array).map_or(0, Vec::len)
}

/// Queue entries are `[number, prompt_id, prompt, extra_data, outputs]`.
fn in_queue(queue: &Value, key: &str, prompt_id: &str) -> bool {
    queue
        .get(key)
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry.get(1).and_then(Value::as_str) == Some(prompt_id))
        })
}

/// Every file named in the history outputs, whatever the node called its list
/// (`images`, `gifs`, `audio`, ...).
fn output_files(entry: &Value) -> Vec<Value> {
    let mut files = Vec::new();
    let Some(nodes) = entry.get("outputs").and_then(Value::as_object) else {
        return files;
    };
    for (node_id, node) in nodes {
        for item in node
            .as_object()
            .into_iter()
            .flat_map(Map::values)
            .filter_map(Value::as_array)
            .flatten()
        {
            let Some(filename) = item.get("filename").and_then(Value::as_str) else {
                continue;
            };
            files.push(json!({
                "node_id": node_id,
                "filename": filename,
                "subfolder": item.get("subfolder").and_then(Value::as_str).unwrap_or_default(),
                "type": item.get("type").and_then(Value::as_str).unwrap_or("output"),
            }));
        }
    }
    files
}

fn is_image(filename: &str) -> bool {
    filename.rsplit_once('.').is_some_and(|(_, extension)| {
        IMAGE_EXTENSIONS
            .iter()
            .any(|image| extension.eq_ignore_ascii_case(image))
    })
}
