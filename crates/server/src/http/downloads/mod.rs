//! Public, loopback and legacy entry points for one download queue.

mod batch;
pub(crate) mod present;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use application::acquisition::{self, AdapterFailure, DownloadInput, DownloadMode, TokenReason};
use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use contracts::v1::{
    ConflictPolicy, DownloadOutcome, DownloadRequest, DownloadResponse, ResourceItem,
};
use domain::acquisition::{Category, FailureCode, JobId};
use infrastructure::{
    catalog::Catalog,
    download_queue::{DownloadQueue, EnqueueResult, QueueError},
    shared::redact::Redactor,
};
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Iso8601};

use super::{error, error_response, legacy};

const BASE: &str = "/api/v1/downloads";
pub(super) const LEG_IMPORT_PATH: &str = "/api/import_models";

#[derive(Clone)]
struct Downloads {
    queue: DownloadQueue,
    catalog: Arc<Catalog>,
    redactor: Arc<Redactor>,
}

pub(crate) fn routes(
    queue: DownloadQueue,
    catalog: Arc<Catalog>,
    redactor: Arc<Redactor>,
) -> (Router, Router) {
    let state = Downloads {
        queue,
        catalog,
        redactor,
    };
    let legacy_routes = Router::<Downloads>::new().route(
        LEG_IMPORT_PATH,
        post(batch::import_legacy).fallback(legacy::method_not_allowed),
    );
    let public = Router::<Downloads>::new()
        .route(
            BASE,
            get(list).post(create).fallback(error::method_not_allowed),
        )
        .route(
            &format!("{BASE}/packs"),
            post(batch::packs).fallback(error::method_not_allowed),
        )
        .route(
            &format!("{BASE}/import"),
            post(batch::import).fallback(error::method_not_allowed),
        )
        .route(
            &format!("{BASE}/export"),
            get(export).fallback(error::method_not_allowed),
        )
        .route(
            &format!("{BASE}/{{id}}"),
            delete(remove).fallback(error::method_not_allowed),
        )
        .route(
            &format!("{BASE}/{{id}}/{{action}}"),
            post(action).fallback(error::method_not_allowed),
        )
        .merge(legacy_routes.clone())
        .with_state(state.clone());
    let loopback = Router::<Downloads>::new()
        .route(
            "/internal/v1/downloads/import",
            post(batch::import_url).fallback(error::method_not_allowed),
        )
        .merge(legacy_routes)
        .with_state(state);
    (public, loopback)
}

async fn list(State(state): State<Downloads>) -> Json<Vec<contracts::v1::DownloadJob>> {
    Json(state.queue.list().into_iter().map(present::job).collect())
}

async fn create(
    State(state): State<Downloads>,
    body: Result<Json<DownloadRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return invalid("Supply a download URL and model category.");
    };
    let Ok(category) = Category::new(body.category) else {
        return invalid("Use a valid model category.");
    };
    let on_conflict = body.on_conflict.map(|policy| match policy {
        ConflictPolicy::Overwrite => acquisition::ConflictPolicy::Overwrite,
        ConflictPolicy::KeepBoth => acquisition::ConflictPolicy::KeepBoth,
        ConflictPolicy::Skip => acquisition::ConflictPolicy::Skip,
    });
    let input = DownloadInput {
        url: body.url,
        name: body.name,
        category,
        on_conflict,
    };
    match state.queue.enqueue(input, DownloadMode::Custom).await {
        Ok(result) => {
            let status = if matches!(
                result,
                EnqueueResult::Created(_) | EnqueueResult::Retrying(_)
            ) {
                StatusCode::ACCEPTED
            } else {
                StatusCode::OK
            };
            let (outcome, job) = submitted(result);
            (
                status,
                Json(DownloadResponse {
                    result: outcome,
                    job: job.map(present::job),
                }),
            )
                .into_response()
        }
        Err(error) => queue_error(error),
    }
}

pub(super) fn submitted(
    result: EnqueueResult,
) -> (DownloadOutcome, Option<domain::acquisition::DownloadJob>) {
    match result {
        EnqueueResult::Created(job) => (DownloadOutcome::Created, Some(job)),
        EnqueueResult::Retrying(job) => (DownloadOutcome::Retrying, Some(job)),
        EnqueueResult::Duplicate(job) => (DownloadOutcome::Duplicate, Some(job)),
        EnqueueResult::AlreadyDownloaded => (DownloadOutcome::AlreadyDownloaded, None),
    }
}

async fn action(
    State(state): State<Downloads>,
    Path((id, action)): Path<(String, String)>,
) -> Response {
    let Ok(id) = id.parse() else {
        return error::not_found();
    };
    let result = match action.as_str() {
        "pause" => state.queue.pause(id).await,
        "resume" => state.queue.resume(id).await,
        "cancel" => state.queue.cancel(id).await,
        "retry" => state.queue.retry(id).await,
        _ => return error::not_found(),
    };
    match result {
        Ok(job) => Json(present::job(job)).into_response(),
        Err(error) => queue_error(error),
    }
}

async fn remove(State(state): State<Downloads>, Path(id): Path<String>) -> Response {
    let Ok(id) = id.parse() else {
        return error::not_found();
    };
    match state.queue.delete(id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => queue_error(error),
    }
}

async fn export(
    State(state): State<Downloads>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let ids = query.get("ids").filter(|ids| !ids.is_empty()).map(|ids| {
        ids.split(',')
            .map(str::parse)
            .collect::<Result<Vec<JobId>, _>>()
    });
    let Ok(ids) = ids.transpose() else {
        return invalid("Supply a comma-separated list of job IDs.");
    };
    let items: Vec<_> = state
        .queue
        .export(ids.as_deref())
        .into_iter()
        .map(|item| ResourceItem {
            name: item.name,
            url: item.url,
            category: item.category.to_string(),
        })
        .collect();
    let timestamp = OffsetDateTime::now_utc()
        .format(&Iso8601::DEFAULT)
        .unwrap_or_default();
    let attachment = HeaderValue::from_str(&format!(
        "attachment; filename=\"export-download-list-{timestamp}.json\""
    ))
    .expect("the ISO timestamp is valid in a header");
    ([(header::CONTENT_DISPOSITION, attachment)], Json(items)).into_response()
}

fn invalid(message: &str) -> Response {
    error_response(StatusCode::UNPROCESSABLE_ENTITY, "invalid", message)
}

fn queue_error(error: QueueError) -> Response {
    match error {
        QueueError::NotFound => error::not_found(),
        QueueError::InvalidTransition => error_response(
            StatusCode::CONFLICT,
            "invalid_transition",
            "This action is unavailable for the current job state.",
        ),
        QueueError::NameConflict => error::with_details(
            StatusCode::CONFLICT,
            "name_conflict",
            "A file with that name already exists.",
            Some(json!({ "choices": ["overwrite", "keep_both", "skip"] })),
        ),
        QueueError::Full => error_response(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "The download queue is full.",
        ),
        QueueError::Failed(failure) => failure_response(failure),
        QueueError::TokenRequired { job, reason } => token_response(*job, reason),
        QueueError::Closed => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "The download queue is shutting down.",
        ),
        QueueError::Storage => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Could not store the download queue.",
        ),
    }
}

fn token_response(job: domain::acquisition::DownloadJob, reason: TokenReason) -> Response {
    let details = present::token_required(job, reason).map(|event| {
        json!({
            "provider": event.provider,
            "reason": event.reason,
            "job_id": event.job_id,
        })
    });
    error::with_details(
        StatusCode::UNPROCESSABLE_ENTITY,
        "token_required",
        "The provider requires a valid token.",
        details,
    )
}

fn failure_response(failure: AdapterFailure) -> Response {
    let (status, code) = match failure.failure.code {
        FailureCode::Unsupported => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
        FailureCode::TokenRequired => (StatusCode::UNPROCESSABLE_ENTITY, "token_required"),
        FailureCode::Engine => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        _ => (StatusCode::BAD_GATEWAY, "upstream"),
    };
    error_response(status, code, &failure.failure.message())
}
