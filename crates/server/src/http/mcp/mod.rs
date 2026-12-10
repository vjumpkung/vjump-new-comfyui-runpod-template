//! MCP (Model Context Protocol) endpoint on the public listener: `POST /mcp` over stateless
//! streamable HTTP. It lets an AI client drive this pod's ComfyUI. The access guard covers
//! it like every other public route (a bearer token is accepted here only).

mod tools;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::Router;
use domain::comfy_runtime::RuntimeState;
use infrastructure::{comfy_api::ComfyApi, download_queue::DownloadQueue};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};
use tokio::sync::watch;

use tools::ComfyTools;

/// Route of the MCP endpoint.
pub(crate) const PATH: &str = "/mcp";

/// Largest accepted request body: an image upload is up to 10 MiB before base64 (about 13.4 MiB).
const MAX_REQUEST_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Everything the tools need, built once by the composition root.
#[derive(Clone)]
pub(crate) struct Mcp {
    pub comfy: Arc<ComfyApi>,
    /// The supervised state, read before every ComfyUI call.
    pub runtime: Arc<dyn Fn() -> RuntimeState + Send + Sync>,
    /// The public ComfyUI URL (RunPod proxy, VastAI port or override), when one is known.
    pub comfy_url: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    pub downloads: DownloadQueue,
    /// Becomes `true` at shutdown so a waiting `get_job` returns.
    pub stop: watch::Receiver<bool>,
}

pub(crate) fn routes(state: Mcp) -> Router {
    let tools = ComfyTools::new(state);
    // Stateless: each POST is answered on its own, with no session to expire or resume.
    // The Host header is not restricted because the pod is reached through proxies, and
    // Origin is checked by the access guard rather than by rmcp.
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .disable_allowed_hosts()
        .with_max_request_body_bytes(MAX_REQUEST_BODY_BYTES);
    let service = StreamableHttpService::new(
        move || Ok(tools.clone()),
        Arc::new(NeverSessionManager::default()),
        config,
    );
    Router::new().route_service(PATH, service)
}
