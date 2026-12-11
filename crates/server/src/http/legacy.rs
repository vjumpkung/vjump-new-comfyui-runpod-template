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
use domain::comfy_runtime::RuntimeState;
use infrastructure::system::{SystemSnapshot, TorchState};
use serde_json::json;

use super::AppState;

pub(super) const CHECK_CUDA_PATH: &str = "/api/checkcuda";

pub(super) fn is_path(path: &str) -> bool {
    matches!(
        path,
        CHECK_CUDA_PATH | super::downloads::LEG_IMPORT_PATH | super::nodes::LEG_NODE_PATH
    ) || path
        .strip_prefix(super::nodes::LEG_NODE_PATH)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Preserve the legacy FastAPI error shape.
pub(super) fn error(status: StatusCode, detail: &str) -> Response {
    (status, Json(json!({ "detail": detail }))).into_response()
}

pub(super) async fn method_not_allowed() -> Response {
    error(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed")
}

/// LEG-1 `GET /api/checkcuda`. All fields come from cached snapshots.
pub(super) async fn check_cuda(State(state): State<Arc<AppState>>) -> Json<CheckCudaResponse> {
    Json((state.check_cuda)())
}

pub(crate) fn present(
    snapshot: SystemSnapshot,
    lifecycle: RuntimeState,
    runpod_id: &str,
) -> CheckCudaResponse {
    let pending = snapshot.torch.state == TorchState::Pending;
    let cuda = if pending {
        snapshot.nvml_gpu_detected
    } else {
        snapshot.torch.cuda_available.unwrap_or(false)
    };
    let gpu_name = snapshot
        .torch
        .device_name
        .or_else(|| snapshot.gpus.into_iter().next().map(|gpu| gpu.name))
        .unwrap_or_default();
    let running = matches!(lifecycle, RuntimeState::Running | RuntimeState::External);
    CheckCudaResponse {
        cuda,
        gpu_name,
        pytorch_version: if pending {
            String::new()
        } else {
            snapshot.torch.torch_version.unwrap_or_default()
        },
        runpod_id: runpod_id.to_owned(),
        status: if running { "RUNNING" } else { "NOT_RUNNING" }.to_owned(),
        ui: "COMFY".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use infrastructure::system::{Gpu, System, SystemOptions};

    use super::*;

    #[test]
    fn leg1_uses_nvml_while_torch_is_pending_then_uses_the_torch_result() {
        let mut snapshot = System::new(SystemOptions::default()).snapshot();
        snapshot.gpus.push(Gpu {
            index: 0,
            name: "Fixture GPU".to_owned(),
            vram_total: 1024,
            vram_used: 0,
            utilization: None,
            driver: "fixture".to_owned(),
        });
        let smi_only = present(snapshot.clone(), RuntimeState::Starting, "fixture");
        assert!(!smi_only.cuda);
        assert_eq!(smi_only.status, "NOT_RUNNING");

        snapshot.nvml_gpu_detected = true;
        let pending = present(snapshot.clone(), RuntimeState::External, "fixture");
        assert!(pending.cuda);
        assert_eq!(pending.gpu_name, "Fixture GPU");
        assert_eq!(pending.pytorch_version, "");
        assert_eq!(pending.status, "RUNNING");

        snapshot.torch.state = TorchState::Ok;
        snapshot.torch.cuda_available = Some(false);
        snapshot.torch.torch_version = Some("2.10.0+cu130".to_owned());
        let ready = present(snapshot, RuntimeState::Running, "fixture");
        assert!(!ready.cuda);
        assert_eq!(ready.pytorch_version, "2.10.0+cu130");
        assert_eq!(ready.status, "RUNNING");
    }
}
