//! PH3 catalog, pack preview, and category endpoints.

use std::{sync::Arc, time::Duration};

use application::acquisition::Resolver;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use contracts::v1::{
    CatalogCategory, CatalogPack, CatalogSnapshot, CatalogSource, CatalogUpdated, InvalidItem,
    ModelCategory, PackPreview, PackPreviewItem, ResourceItem, WsEvent,
};
use domain::acquisition::Category;
use futures_util::{StreamExt, stream};
use infrastructure::{
    catalog::{self, Catalog, CatalogError},
    categories::CategoryMap,
    fs::metadata_contained,
    model_sources::ModelSources,
    shared::redact::Redactor,
};
use tokio::sync::{Semaphore, broadcast};

use super::{error, error_response};

#[derive(Clone)]
struct CatalogRoutes {
    catalog: Arc<Catalog>,
    categories: Arc<CategoryMap>,
    sources: Arc<ModelSources>,
    previews: Arc<Semaphore>,
    redactor: Arc<Redactor>,
    events: broadcast::Sender<Arc<WsEvent>>,
}

pub(crate) fn routes(
    catalog: Arc<Catalog>,
    categories: Arc<CategoryMap>,
    sources: Arc<ModelSources>,
    redactor: Arc<Redactor>,
    events: broadcast::Sender<Arc<WsEvent>>,
) -> Router {
    Router::<CatalogRoutes>::new()
        .route(
            "/api/v1/catalog",
            get(index).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/catalog/refresh",
            post(refresh).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/catalog/packs/{id}",
            get(preview).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/categories",
            get(category_list).fallback(error::method_not_allowed),
        )
        .with_state(CatalogRoutes {
            catalog,
            categories,
            sources,
            previews: Arc::new(Semaphore::new(8)),
            redactor,
            events,
        })
}

async fn index(State(state): State<CatalogRoutes>) -> Json<CatalogSnapshot> {
    Json(present(state.catalog.get().await, &state.redactor))
}

async fn refresh(State(state): State<CatalogRoutes>) -> Json<CatalogSnapshot> {
    let snapshot = present(state.catalog.refresh().await, &state.redactor);
    let _ = state
        .events
        .send(Arc::new(WsEvent::CatalogUpdated(CatalogUpdated {
            source: snapshot.source,
            fetched_at_ms: snapshot.fetched_at_ms,
        })));
    Json(snapshot)
}

async fn preview(State(state): State<CatalogRoutes>, Path(id): Path<String>) -> Response {
    match state.catalog.preview(&id).await {
        Ok(preview) => Json(PackPreview {
            pack: pack(preview.pack, &state.redactor),
            items: stream::iter(preview.items)
                .map(|item| preview_item(&state, item))
                .buffered(8)
                .collect()
                .await,
            invalid: preview
                .invalid
                .into_iter()
                .map(|value| InvalidItem {
                    index: value.index,
                    reason: state.redactor.redact(&value.reason).into_owned(),
                })
                .collect(),
        })
        .into_response(),
        Err(error) => catalog_error(error),
    }
}

async fn preview_item(state: &CatalogRoutes, value: catalog::ResourceItem) -> PackPreviewItem {
    let resource = item(&value, &state.redactor);
    let mut output = PackPreviewItem {
        resource,
        size_bytes: None,
        present: None,
    };
    let Ok(source) = state.sources.identify(&value.url) else {
        return output;
    };
    let Ok(permit) = state.previews.acquire().await else {
        return output;
    };
    let resolved =
        tokio::time::timeout(Duration::from_secs(5), state.sources.resolve(&source)).await;
    drop(permit);
    let Ok(Ok(resolved)) = resolved else {
        return output;
    };
    output.size_bytes = resolved.expected_size;
    if let Ok(category) = Category::new(value.category)
        && let Ok(root) = state.categories.location(&category).await
    {
        output.present = Some(
            metadata_contained(&root, &root.join(resolved.file_name.as_str()))
                .await
                .is_ok_and(|metadata| metadata.is_file()),
        );
    }
    output
}

async fn category_list(State(state): State<CatalogRoutes>) -> Json<Vec<ModelCategory>> {
    let categories = state
        .categories
        .list()
        .await
        .into_iter()
        .map(|value| ModelCategory {
            name: value.name,
            dir: value.dir.to_string_lossy().into_owned(),
            common: value.common,
        })
        .collect();
    Json(categories)
}

fn present(value: catalog::CatalogSnapshot, redactor: &Redactor) -> CatalogSnapshot {
    CatalogSnapshot {
        source: match value.source {
            catalog::CatalogSource::Remote => CatalogSource::Remote,
            catalog::CatalogSource::Cache => CatalogSource::Cache,
            catalog::CatalogSource::Bundled => CatalogSource::Bundled,
        },
        fetched_at_ms: value.fetched_at_ms.unwrap_or_default(),
        error: value
            .error
            .map(|error| redactor.redact(&error).into_owned()),
        warnings: value.warnings,
        categories: value
            .categories
            .into_iter()
            .map(|value| CatalogCategory {
                name: redactor.redact(&value.name).into_owned(),
                packs: value
                    .packs
                    .into_iter()
                    .map(|value| pack(value, redactor))
                    .collect(),
            })
            .collect(),
    }
}

fn pack(value: catalog::Pack, redactor: &Redactor) -> CatalogPack {
    CatalogPack {
        id: value.id,
        name: redactor.redact(&value.name).into_owned(),
        url: catalog::public_url(redactor, &value.url),
    }
}

fn item(value: &catalog::ResourceItem, redactor: &Redactor) -> ResourceItem {
    ResourceItem {
        name: redactor.redact(&value.name).into_owned(),
        url: catalog::public_url(redactor, &value.url),
        category: value.category.clone(),
    }
}

pub(super) fn catalog_error(error: CatalogError) -> Response {
    let (status, code, message) = match error {
        CatalogError::PackNotFound => (StatusCode::NOT_FOUND, "not_found", "Model pack not found."),
        CatalogError::InvalidUrl => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            "Enter an absolute HTTP or HTTPS URL.",
        ),
        CatalogError::TooLarge | CatalogError::TooManyItems => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "The resource list exceeds its size or item limit.",
        ),
        CatalogError::InvalidJson => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid",
            "The resource list must be a JSON array.",
        ),
        CatalogError::Unavailable | CatalogError::HttpStatus(_) => (
            StatusCode::BAD_GATEWAY,
            "upstream",
            "Could not fetch the resource list. Check the URL and try again.",
        ),
    };
    error_response(status, code, message)
}
