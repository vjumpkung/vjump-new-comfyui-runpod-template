//! Legacy (LEG) routes that external scripts depend on. Their shapes are frozen
//! (`04-contracts.md` section 5).

use std::sync::Arc;

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use contracts::legacy::CheckCudaResponse;
use serde_json::json;

use super::AppState;

pub(super) const CHECK_CUDA_PATH: &str = "/api/checkcuda";

/// Preserve the legacy FastAPI error shape.
pub(super) fn error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

pub(super) async fn method_not_allowed() -> Response {
    error(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed")
}

/// LEG-1 `GET /api/checkcuda`.
///
/// PH1 interim (D-36): the probe-backed values arrive with FR-BE-LEG-1 in PH2, so until then
/// the answer is fixed except for `runpod_id`, which is `RUNPOD_POD_ID` or an empty string.
pub(super) async fn check_cuda(State(state): State<Arc<AppState>>) -> Json<CheckCudaResponse> {
    Json(CheckCudaResponse {
        cuda: false,
        gpu_name: String::new(),
        pytorch_version: String::new(),
        runpod_id: state.runpod_pod_id.clone(),
        status: "NOT_RUNNING".to_owned(),
        ui: "COMFY".to_owned(),
    })
}
