//! HTTP presentation: the public router (web UI, `/api/v1`, LEG routes) and the loopback
//! router (LEG routes and `/internal/v1`). The loopback router never serves
//! static files and never binds a non-loopback address (FR-BE-CFG-3).

pub(crate) mod access;
pub(crate) mod diagnostics;
pub(crate) mod downloads;
mod error;
pub(crate) mod files;
mod health;
mod layers;
pub(crate) mod legacy;
mod logs;
pub(crate) mod mcp;
pub(crate) mod model_catalog;
pub(crate) mod nodes;
pub(crate) mod runtime;
pub(crate) mod settings;
mod static_files;
pub(crate) mod system;
pub(crate) mod ws;

#[cfg(test)]
mod tests;

use std::{path::PathBuf, sync::Arc};

use application::health::GetHealth;
use axum::{Router, extract::Request, response::Response, routing::get};
use contracts::legacy::CheckCudaResponse;
use infrastructure::{comfy_runtime::ComfyRuntime, program_log::ProgramLog};
use tower::ServiceExt;

pub use error::error_response;

/// Everything the controllers need, built once by the composition root.
pub struct AppState {
    /// The health use case.
    pub health: GetHealth,
    check_cuda: Box<dyn Fn() -> CheckCudaResponse + Send + Sync>,
}

impl AppState {
    /// Constructs common listener state. LEG-1 reads the supplied cached presenter.
    pub fn new(
        health: GetHealth,
        check_cuda: impl Fn() -> CheckCudaResponse + Send + Sync + 'static,
    ) -> Self {
        Self {
            health,
            check_cuda: Box::new(check_cuda),
        }
    }
}

/// Core public routes and the web UI from `web_dist`.
pub fn public_router(state: Arc<AppState>, web_dist: PathBuf) -> Router {
    public_with_routes(state, web_dist, Router::new())
}

pub(crate) fn public_with_routes(
    state: Arc<AppState>,
    web_dist: PathBuf,
    routes: Router,
) -> Router {
    public_with_access(state, web_dist, routes, access::Access::new(None))
}

pub(crate) fn public_with_access(
    state: Arc<AppState>,
    web_dist: PathBuf,
    routes: Router,
    access: access::Access,
) -> Router {
    let static_files = static_files::router(web_dist);
    let router = Router::new()
        .route(
            "/api/v1/health",
            get(health::get_health).fallback(error::method_not_allowed),
        )
        .route(
            legacy::CHECK_CUDA_PATH,
            get(legacy::check_cuda).fallback(legacy::method_not_allowed),
        )
        .fallback(move |request: Request| api_or_static(static_files.clone(), request))
        .with_state(state);
    layers::apply(access::apply(router.merge(routes), access))
}

/// Core loopback routes.
pub fn loopback_router(state: Arc<AppState>) -> Router {
    loopback_with_routes(state, Router::new())
}

pub(crate) fn loopback_with_routes(state: Arc<AppState>, routes: Router) -> Router {
    let router = Router::new()
        .route(
            legacy::CHECK_CUDA_PATH,
            get(legacy::check_cuda).fallback(legacy::method_not_allowed),
        )
        .fallback(error::not_found_handler)
        .with_state(state);
    layers::apply(router.merge(routes))
}

pub(crate) fn public_runtime_routes(
    runtime: ComfyRuntime,
    log: Arc<ProgramLog>,
    hub: ws::WsHub,
) -> Router {
    let log_routes = Router::new()
        .route(
            "/api/v1/logs",
            get(logs::snapshot).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/logs/download",
            get(logs::download).fallback(error::method_not_allowed),
        )
        .with_state(log);
    let ws_route = Router::new()
        .route(
            "/api/v1/ws",
            get(ws::upgrade).fallback(error::method_not_allowed),
        )
        .with_state(hub);
    runtime::routes(runtime, "/api/v1/runtime", "/api/v1/runtime")
        .merge(log_routes)
        .merge(ws_route)
}

pub(crate) fn loopback_runtime_routes(runtime: ComfyRuntime) -> Router {
    runtime::routes(
        runtime,
        "/internal/v1/runtime",
        "/internal/v1/runtime/status",
    )
}

/// Unknown API paths get the error envelope; everything else is the web UI.
async fn api_or_static(static_files: Router, request: Request) -> Response {
    let path = request.uri().path();
    if is_api_path(path) || path == "/ws" || path.starts_with("/ws/") {
        return error::not_found();
    }
    match static_files.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

fn is_api_path(path: &str) -> bool {
    ["/api", "/internal"].iter().any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}
