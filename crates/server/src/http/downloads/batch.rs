use std::collections::HashSet;

use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use contracts::{
    legacy::ImportModelsResponse,
    v1::{BatchItem, BatchResponse, DownloadOutcome, ImportRequest, PacksRequest},
};
use infrastructure::catalog::{self, CatalogError, ResourceItem, ResourceList};
use serde_json::Value;

use super::{
    DownloadInput, DownloadMode, Downloads, FailureCode, QueueError, invalid, legacy, submitted,
};
use crate::http::model_catalog::catalog_error;

const MAX_ITEMS: usize = 2_000;

pub(super) async fn packs(
    State(state): State<Downloads>,
    body: Result<Json<PacksRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return invalid("Supply the IDs of the packs to queue.");
    };
    let excluded: HashSet<_> = body.exclude_urls.unwrap_or_default().into_iter().collect();
    if body.pack_ids.is_empty() || body.pack_ids.len() > MAX_ITEMS || excluded.len() > MAX_ITEMS {
        return invalid("Select between 1 and 2,000 packs and supply at most 2,000 exclusions.");
    }
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for id in body.pack_ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        match state.catalog.preview(&id).await {
            Ok(pack) => {
                let list = ResourceList {
                    items: pack.items,
                    invalid: pack.invalid,
                };
                entries.extend(ordered(list).filter(|item| {
                    item.as_ref().is_none_or(|item| {
                        !excluded.contains(&item.url)
                            && !excluded.contains(&catalog::public_url(&state.redactor, &item.url))
                    })
                }));
            }
            Err(error) => return catalog_error(error),
        }
        if entries.len() > MAX_ITEMS {
            return catalog_error(CatalogError::TooManyItems);
        }
    }
    accepted(&state, entries).await
}

pub(super) async fn import(
    State(state): State<Downloads>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Ok(Json(Value::Object(mut body))) = body else {
        return import_error();
    };
    let list = match (body.remove("url"), body.remove("items")) {
        (Some(Value::String(url)), None) => state.catalog.fetch_resource_list(&url).await,
        (None, Some(items @ Value::Array(_))) => parse_inline(&items),
        _ => return import_error(),
    };
    match list {
        Ok(list) => accepted(&state, ordered(list)).await,
        Err(error) => catalog_error(error),
    }
}

pub(super) async fn import_url(
    State(state): State<Downloads>,
    body: Result<Json<ImportRequest>, JsonRejection>,
) -> Response {
    let Ok(Json(ImportRequest {
        url: Some(url),
        items: None,
    })) = body
    else {
        return invalid("Supply the URL of a resource list.");
    };
    match state.catalog.fetch_resource_list(&url).await {
        Ok(list) => {
            let received = list.items.len();
            schedule(state, list);
            (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({ "received": received })),
            )
                .into_response()
        }
        Err(error) => catalog_error(error),
    }
}

pub(super) async fn import_legacy(
    State(state): State<Downloads>,
    body: Result<Json<Value>, JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return legacy::error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Supply a JSON resource list.",
        );
    };
    match parse_inline(&body) {
        Ok(list) => {
            schedule(state, list);
            Json(ImportModelsResponse {
                status: "received".into(),
                message: "Import Models request received.".into(),
            })
            .into_response()
        }
        Err(CatalogError::TooManyItems | CatalogError::TooLarge) => legacy::error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The resource list exceeds its size or item limit.",
        ),
        Err(_) => legacy::error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Supply a JSON resource list.",
        ),
    }
}

fn schedule(state: Downloads, list: ResourceList) {
    tokio::spawn(async move {
        submit_all(&state, ordered(list)).await;
    });
}

fn import_error() -> Response {
    invalid("Supply either a resource-list URL or an items array.")
}

fn parse_inline(items: &Value) -> Result<ResourceList, CatalogError> {
    serde_json::to_vec(items)
        .map_err(|_| CatalogError::InvalidJson)
        .and_then(|bytes| catalog::parse_resource_list(&bytes))
}

fn ordered(list: ResourceList) -> impl Iterator<Item = Option<ResourceItem>> {
    let count = list.items.len() + list.invalid.len();
    let mut items = list.items.into_iter();
    let mut invalid = list.invalid.into_iter().peekable();
    (0..count).map(move |index| {
        if invalid.peek().is_some_and(|entry| entry.index == index) {
            invalid.next();
            None
        } else {
            items.next()
        }
    })
}

async fn accepted(
    state: &Downloads,
    items: impl IntoIterator<Item = Option<ResourceItem>>,
) -> Response {
    (StatusCode::ACCEPTED, Json(submit_all(state, items).await)).into_response()
}

async fn submit_all(
    state: &Downloads,
    items: impl IntoIterator<Item = Option<ResourceItem>>,
) -> BatchResponse {
    let mut results = Vec::new();
    let mut created = 0;
    for item in items {
        let result = match item {
            Some(item) => submit_item(state, item).await,
            None => BatchItem {
                url: String::new(),
                result: DownloadOutcome::Invalid,
                job_id: None,
            },
        };
        if matches!(
            result.result,
            DownloadOutcome::Created | DownloadOutcome::Retrying
        ) {
            created += 1;
        }
        results.push(result);
    }
    BatchResponse {
        created,
        skipped: results.len() - created,
        results,
    }
}

async fn submit_item(state: &Downloads, item: ResourceItem) -> BatchItem {
    let url = catalog::public_url(&state.redactor, &item.url);
    let mut output = BatchItem {
        url,
        result: DownloadOutcome::Invalid,
        job_id: None,
    };
    let Ok(category) = domain::acquisition::Category::new(item.category) else {
        return output;
    };
    let input = DownloadInput {
        url: item.url,
        name: Some(item.name),
        category,
        on_conflict: None,
    };
    match state.queue.enqueue(input, DownloadMode::Batch).await {
        Ok(result) => {
            let (outcome, job) = submitted(result);
            output.result = outcome;
            output.job_id = job.map(|job| job.id.to_string());
        }
        Err(QueueError::TokenRequired { job, .. }) => {
            output.result = DownloadOutcome::TokenRequired;
            output.job_id = Some(job.id.to_string());
        }
        Err(QueueError::Failed(error)) => {
            output.result = match error.failure.code {
                FailureCode::Unsupported => DownloadOutcome::Invalid,
                FailureCode::TokenRequired => DownloadOutcome::TokenRequired,
                _ => DownloadOutcome::Failed,
            }
        }
        Err(_) => output.result = DownloadOutcome::Failed,
    }
    output
}
