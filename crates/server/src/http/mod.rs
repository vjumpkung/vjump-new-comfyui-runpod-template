//! HTTP presentation: the public router (web UI, `/api/v1`, LEG routes) and the loopback
//! router (LEG routes and, from PH2, `/internal/v1`). The loopback router never serves
//! static files and never binds a non-loopback address (FR-BE-CFG-3).

mod error;
mod health;
mod layers;
mod legacy;
mod static_files;

#[cfg(test)]
mod tests;

use std::{path::PathBuf, sync::Arc};

use application::health::GetHealth;
use axum::{Router, extract::Request, response::Response, routing::get};
use tower::ServiceExt;

pub use error::error_response;

/// Everything the controllers need, built once by the composition root.
pub struct AppState {
    /// The health use case.
    pub health: GetHealth,
    /// `RUNPOD_POD_ID`, or an empty string.
    pub runpod_pod_id: String,
}

/// Router of the public listener: `GET /api/v1/health`, LEG-1, a 404 envelope for every other
/// `/api/*` and `/internal/*` path, and the web UI from `web_dist` for the rest.
pub fn public_router(state: Arc<AppState>, web_dist: PathBuf) -> Router {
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
    layers::apply(router)
}

/// Router of the loopback listener: LEG-1 only for now; everything else is a 404 envelope.
pub fn loopback_router(state: Arc<AppState>) -> Router {
    let router = Router::new()
        .route(
            legacy::CHECK_CUDA_PATH,
            get(legacy::check_cuda).fallback(legacy::method_not_allowed),
        )
        .fallback(error::not_found_handler)
        .with_state(state);
    layers::apply(router)
}

/// Unknown API paths get the error envelope; everything else is the web UI.
async fn api_or_static(static_files: Router, request: Request) -> Response {
    if is_api_path(request.uri().path()) {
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
