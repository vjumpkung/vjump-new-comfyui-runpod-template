//! Installed custom-node list and maintenance routes.

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use contracts::v1::InstalledNode;
use infrastructure::custom_nodes::{
    InstalledNode as Node, InstalledNodes, NodeAction, NodeActionError,
};

use crate::http::{error, error_response};

pub(crate) fn routes(installed: InstalledNodes) -> Router {
    Router::new()
        .route(
            "/api/v1/nodes",
            get(list).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/nodes/{name}",
            delete(uninstall).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/nodes/{name}/{action}",
            post(change).fallback(error::method_not_allowed),
        )
        // Install-job GET/POST paths take precedence over a folder named "jobs".
        .route("/api/v1/nodes/jobs", delete(uninstall_jobs_folder))
        .route("/api/v1/nodes/jobs/{id}", post(change_jobs_folder))
        .with_state(installed)
}

async fn list(State(installed): State<InstalledNodes>) -> Response {
    match installed.list().await {
        Ok(nodes) => Json(nodes.into_iter().map(present).collect::<Vec<_>>()).into_response(),
        Err(error) => action_error(error),
    }
}

async fn change(
    State(installed): State<InstalledNodes>,
    Path((name, action)): Path<(String, String)>,
) -> Response {
    change_node(installed, name, &action).await
}

async fn change_jobs_folder(
    State(installed): State<InstalledNodes>,
    Path(action): Path<String>,
) -> Response {
    change_node(installed, "jobs".to_owned(), &action).await
}

async fn uninstall(State(installed): State<InstalledNodes>, Path(name): Path<String>) -> Response {
    run(installed, name, NodeAction::Uninstall).await
}

async fn uninstall_jobs_folder(State(installed): State<InstalledNodes>) -> Response {
    run(installed, "jobs".to_owned(), NodeAction::Uninstall).await
}

async fn change_node(installed: InstalledNodes, name: String, action: &str) -> Response {
    let action = match action {
        "enable" => NodeAction::Enable,
        "disable" => NodeAction::Disable,
        "update" => NodeAction::Update,
        _ => return error::not_found(),
    };
    run(installed, name, action).await
}

async fn run(installed: InstalledNodes, name: String, action: NodeAction) -> Response {
    // Finish a mutation and hold the gate even if the client disconnects.
    match tokio::spawn(async move { installed.change(name, action).await }).await {
        Ok(Ok(Some(node))) => Json(present(node)).into_response(),
        Ok(Ok(None)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Err(error)) => action_error(error),
        Err(_) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "The node operation stopped unexpectedly.",
        ),
    }
}

fn present(node: Node) -> InstalledNode {
    InstalledNode {
        name: node.name,
        enabled: node.enabled,
        remote: node.remote,
        branch: node.branch,
        commit: node.commit,
        dirty: node.dirty,
    }
}

fn action_error(error: NodeActionError) -> Response {
    let (status, code) = match error {
        NodeActionError::InvalidName => (StatusCode::UNPROCESSABLE_ENTITY, "invalid"),
        NodeActionError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
        NodeActionError::Conflict => (StatusCode::CONFLICT, "name_conflict"),
        NodeActionError::NotGit => (StatusCode::CONFLICT, "not_git"),
        NodeActionError::Dirty => (StatusCode::CONFLICT, "dirty_checkout"),
        NodeActionError::Pull => (StatusCode::CONFLICT, "update_refused"),
        NodeActionError::Dependencies => (StatusCode::BAD_GATEWAY, "dependencies_failed"),
        NodeActionError::Unavailable => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    };
    error_response(status, code, &error.to_string())
}
