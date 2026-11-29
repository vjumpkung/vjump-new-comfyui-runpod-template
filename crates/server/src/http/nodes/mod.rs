//! Custom-node install jobs: `/api/v1/nodes/jobs` (public listener) and the frozen LEG-2/LEG-3
//! routes `/api/install_custom_node[/{job_id}]` (both listeners).

mod installed;
pub(crate) use installed::routes as installed_routes;

#[cfg(test)]
mod tests;

use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use contracts::{
    legacy::InstallCustomNodeRequest,
    v1::{
        CreateNodeJobRequest, DependencyMethod, NodeItem, NodeItemEvent, NodeItemStatus,
        NodeItemSummary, NodeJob, NodeJobEvent, NodeJobStatus, NodeJobSummary, NodeLogEvent,
        WsEvent,
    },
};
use domain::custom_nodes::{
    self as nodes, DependencyMethod as DomainMethod, NodeInstallItem, NodeInstallJob,
};
use infrastructure::custom_nodes::{FieldError, NodeEvent, NodeJobs, SubmitError};
use serde_json::{Value, json};

use super::{error, error_response, legacy};

const BASE: &str = "/api/v1/nodes/jobs";
pub(super) const LEG_NODE_PATH: &str = "/api/install_custom_node";
const NOT_FOUND: &str = "Custom node installation job not found.";

/// The public router (v1 and legacy) and the loopback router (legacy only).
pub(crate) fn routes(jobs: NodeJobs) -> (Router, Router) {
    let legacy_routes = Router::<NodeJobs>::new()
        .route(
            LEG_NODE_PATH,
            post(legacy_create)
                .get(legacy_list)
                .fallback(legacy::method_not_allowed),
        )
        .route(
            &format!("{LEG_NODE_PATH}/{{job_id}}"),
            get(legacy_get).fallback(legacy::method_not_allowed),
        );
    let public = Router::<NodeJobs>::new()
        .route(
            BASE,
            get(list).post(create).fallback(error::method_not_allowed),
        )
        .route(
            &format!("{BASE}/{{id}}"),
            get(get_job).fallback(error::method_not_allowed),
        )
        .merge(legacy_routes.clone())
        .with_state(jobs.clone());
    let loopback = legacy_routes.with_state(jobs);
    (public, loopback)
}

async fn list(State(jobs): State<NodeJobs>) -> Json<Vec<NodeJobSummary>> {
    Json(jobs.list().iter().map(summary).collect())
}

async fn get_job(State(jobs): State<NodeJobs>, Path(id): Path<String>) -> Response {
    match jobs.get(&id) {
        Some(found) => Json(job(&found)).into_response(),
        None => error_response(StatusCode::NOT_FOUND, "not_found", NOT_FOUND),
    }
}

async fn create(
    State(jobs): State<NodeJobs>,
    body: Result<Json<CreateNodeJobRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return invalid("Supply a list of repository URLs.", Vec::new());
    };
    match jobs.submit_v1(body.urls).await {
        Ok(created) => (StatusCode::ACCEPTED, Json(job(&created))).into_response(),
        Err(SubmitError::Busy) => error_response(
            StatusCode::CONFLICT,
            "busy",
            "A custom node installation is already queued or running.",
        ),
        Err(SubmitError::Invalid(fields)) => {
            invalid("The list of repository URLs is not valid.", fields)
        }
        Err(SubmitError::Internal) => internal(),
    }
}

fn invalid(message: &str, fields: Vec<FieldError>) -> Response {
    let details = (!fields.is_empty()).then(|| {
        let fields: Vec<Value> = fields
            .into_iter()
            .map(|field| json!({ "field": field.field, "message": field.message }))
            .collect();
        json!({ "fields": fields })
    });
    error::with_details(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
        message,
        details,
    )
}

fn internal() -> Response {
    error_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Could not create the installation job.",
    )
}

/// LEG-2 `POST /api/install_custom_node`. Only the structure of the body is checked here;
/// every URL is judged when its item runs.
async fn legacy_create(
    State(jobs): State<NodeJobs>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return legacy::error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Supply a JSON object with 'urls' or 'url'.",
        );
    };
    let urls = match legacy_urls(body) {
        Ok(urls) => urls,
        Err(message) => return legacy::error(StatusCode::UNPROCESSABLE_ENTITY, message),
    };
    match jobs.submit_legacy(urls).await {
        Ok(created) => (StatusCode::ACCEPTED, Json(job(&created))).into_response(),
        Err(SubmitError::Invalid(fields)) => legacy::error(
            StatusCode::UNPROCESSABLE_ENTITY,
            fields
                .first()
                .map_or("Provide at least one custom node URL.", |field| {
                    field.message.as_str()
                }),
        ),
        Err(SubmitError::Busy | SubmitError::Internal) => legacy::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not create the installation job.",
        ),
    }
}

fn legacy_urls(body: Value) -> Result<Vec<String>, &'static str> {
    if !body.is_object() {
        return Err("Supply a JSON object with 'urls' or 'url'.");
    }
    let request: InstallCustomNodeRequest = serde_json::from_value(body)
        .map_err(|_| "'urls' must be a list of strings and 'url' must be a string.")?;
    match (request.urls, request.url) {
        (Some(_), Some(_)) => Err("Provide either 'urls' or 'url', not both."),
        (None, None) => Err("Provide at least one custom node URL."),
        (Some(urls), None) => Ok(urls),
        (None, Some(url)) => Ok(vec![url]),
    }
}

/// LEG-3 `GET /api/install_custom_node`: newest first, without logs.
async fn legacy_list(State(jobs): State<NodeJobs>) -> Json<Vec<NodeJobSummary>> {
    list(State(jobs)).await
}

/// LEG-3 `GET /api/install_custom_node/{job_id}`.
async fn legacy_get(State(jobs): State<NodeJobs>, Path(id): Path<String>) -> Response {
    match jobs.get(&id) {
        Some(found) => Json(job(&found)).into_response(),
        None => legacy::error(StatusCode::NOT_FOUND, NOT_FOUND),
    }
}

fn job_status(status: nodes::NodeJobStatus) -> NodeJobStatus {
    match status {
        nodes::NodeJobStatus::Queued => NodeJobStatus::Queued,
        nodes::NodeJobStatus::Running => NodeJobStatus::Running,
        nodes::NodeJobStatus::Completed => NodeJobStatus::Completed,
        nodes::NodeJobStatus::Partial => NodeJobStatus::Partial,
        nodes::NodeJobStatus::Failed => NodeJobStatus::Failed,
    }
}

fn item_status(status: nodes::NodeItemStatus) -> NodeItemStatus {
    match status {
        nodes::NodeItemStatus::Queued => NodeItemStatus::Queued,
        nodes::NodeItemStatus::Installing => NodeItemStatus::Installing,
        nodes::NodeItemStatus::Installed => NodeItemStatus::Installed,
        nodes::NodeItemStatus::AlreadyInstalled => NodeItemStatus::AlreadyInstalled,
        nodes::NodeItemStatus::Failed => NodeItemStatus::Failed,
    }
}

fn method(method: DomainMethod) -> DependencyMethod {
    match method {
        DomainMethod::NoDependencies => DependencyMethod::NoDependencies,
        DomainMethod::InstallPy => DependencyMethod::InstallPy,
        DomainMethod::RequirementsTxt => DependencyMethod::RequirementsTxt,
    }
}

fn item(item: &NodeInstallItem) -> NodeItem {
    NodeItem {
        index: item.index(),
        url: item.url().to_owned(),
        repository: item.repository().map(str::to_owned),
        status: item_status(item.status()),
        dependency_method: item.dependency_method().map(method),
        message: item.message().to_owned(),
        logs: item.logs().iter().cloned().collect(),
    }
}

fn item_summary(item: &NodeInstallItem) -> NodeItemSummary {
    NodeItemSummary {
        index: item.index(),
        url: item.url().to_owned(),
        repository: item.repository().map(str::to_owned),
        status: item_status(item.status()),
        dependency_method: item.dependency_method().map(method),
        message: item.message().to_owned(),
    }
}

/// The job with every item's log.
pub(crate) fn job(job: &NodeInstallJob) -> NodeJob {
    NodeJob {
        job_id: job.id().to_owned(),
        status: job_status(job.status()),
        message: job.message().to_owned(),
        restarted: job.restarted(),
        created_at: job.created_at_ms(),
        results: job.items().iter().map(item).collect(),
    }
}

/// The job without logs, for lists.
pub(crate) fn summary(job: &NodeInstallJob) -> NodeJobSummary {
    NodeJobSummary {
        job_id: job.id().to_owned(),
        status: job_status(job.status()),
        message: job.message().to_owned(),
        restarted: job.restarted(),
        created_at: job.created_at_ms(),
        results: job.items().iter().map(item_summary).collect(),
    }
}

/// The WebSocket frame of one service event.
pub(crate) fn event(event: NodeEvent) -> WsEvent {
    match event {
        NodeEvent::Job {
            job_id,
            status,
            message,
            restarted,
        } => WsEvent::NodeJob(NodeJobEvent {
            job_id,
            status: job_status(status),
            message,
            restarted,
        }),
        NodeEvent::Item {
            job_id,
            index,
            url,
            repository,
            status,
            dependency_method,
            message,
        } => WsEvent::NodeItem(NodeItemEvent {
            job_id,
            index,
            url,
            repository,
            status: item_status(status),
            dependency_method: dependency_method.map(method),
            message,
        }),
        NodeEvent::Log {
            job_id,
            index,
            line,
        } => WsEvent::NodeLog(NodeLogEvent {
            job_id,
            index,
            line,
        }),
    }
}
