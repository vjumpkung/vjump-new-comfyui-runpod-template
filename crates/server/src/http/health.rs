//! `GET /api/v1/health` (FR-BE-CFG-5): controller and presenter.

use std::sync::Arc;

use application::health::Health;
use axum::{Json, extract::State};
use contracts::v1::{HealthResponse, HealthStatus};

use super::AppState;

/// Controller: runs the use case and presents the result. No GPU, disk or network access.
pub(super) async fn get_health(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    let health = state
        .health
        .execute()
        .await
        .unwrap_or_else(|never| match never {});
    Json(present(health))
}

/// Presenter: application output to the wire DTO.
fn present(health: Health) -> HealthResponse {
    HealthResponse {
        status: HealthStatus::Ok,
        version: health.version,
        commit: health.commit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presents_the_health_as_the_wire_dto() {
        let response = present(Health {
            version: "1.2.3".to_owned(),
            commit: "abc1234".to_owned(),
        });
        assert_eq!(
            response,
            HealthResponse {
                status: HealthStatus::Ok,
                version: "1.2.3".to_owned(),
                commit: "abc1234".to_owned(),
            }
        );
    }
}
