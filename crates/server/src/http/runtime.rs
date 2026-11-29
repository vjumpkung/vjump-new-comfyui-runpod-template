//! Presentation and routes for the ComfyUI supervisor.

use application::comfy_runtime::{ActionError, RuntimeAction};
use axum::{
    Json, Router,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use contracts::v1::{RuntimeExit, RuntimeState, RuntimeStatus};
use domain::comfy_runtime::{RuntimeState as Lifecycle, RuntimeStatus as DomainStatus};
use infrastructure::comfy_runtime::ComfyRuntime;

use super::{error, error_response};

pub(super) fn routes(runtime: ComfyRuntime, prefix: &str, snapshot_path: &str) -> Router {
    let snapshot = runtime.clone();
    let mut router = Router::new().route(
        snapshot_path,
        get(move || async move { Json(present(snapshot.snapshot())) })
            .fallback(error::method_not_allowed),
    );
    for (path, action) in [
        ("start", RuntimeAction::Start),
        ("stop", RuntimeAction::Stop),
        ("restart", RuntimeAction::Restart),
    ] {
        let runtime = runtime.clone();
        router = router.route(
            &format!("{prefix}/{path}"),
            post(move || async move {
                let result = match action {
                    RuntimeAction::Start => runtime.start().await,
                    RuntimeAction::Stop => runtime.stop().await,
                    RuntimeAction::Restart => runtime.restart().await,
                };
                accepted(result)
            })
            .fallback(error::method_not_allowed),
        );
    }
    router
}

fn accepted(result: Result<DomainStatus, ActionError>) -> Response {
    match result {
        Ok(status) => (StatusCode::ACCEPTED, Json(present(status))).into_response(),
        Err(error) => {
            let status = match error {
                ActionError::Busy | ActionError::ExternalRuntime => StatusCode::CONFLICT,
                ActionError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            };
            error_response(status, error.as_str(), &error.to_string())
        }
    }
}

pub(crate) fn present(status: DomainStatus) -> RuntimeStatus {
    let state = match status.state {
        Lifecycle::Stopped => RuntimeState::Stopped,
        Lifecycle::Starting => RuntimeState::Starting,
        Lifecycle::Running => RuntimeState::Running,
        Lifecycle::Stopping => RuntimeState::Stopping,
        Lifecycle::Crashed => RuntimeState::Crashed,
        Lifecycle::External => RuntimeState::External,
    };
    RuntimeStatus {
        state,
        pid: status.pid,
        since_ms: status.since_ms,
        last_exit: status.last_exit.map(|exit| RuntimeExit {
            code: exit.code,
            signal: exit.signal,
            reason: exit.reason.as_str().to_owned(),
        }),
        last_lines: (!status.last_lines.is_empty()).then_some(status.last_lines),
    }
}
