//! Output gallery, streaming export and model-library controllers.

use std::{io, path::PathBuf, sync::Arc};

use application::files::{BrowseFiles, DeleteFile, FileError, FileInfo, FileScope, RenameModel};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use contracts::v1::{MediaKind, ModelFile, OutputFile, OutputPage, RenameModelRequest};
use domain::{
    acquisition::Category,
    outputs,
    shared::{RelativePath, SafeName},
};
use futures_util::stream;
use infrastructure::{categories::CategoryMap, files::FileStorage};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::error::{error_response, method_not_allowed, not_found};

const PAGE_SIZE: usize = 48;
const FILE_CHUNK: usize = 256 * 1024;

pub(crate) fn routes(
    output_path: PathBuf,
    state_dir: PathBuf,
    categories: Arc<CategoryMap>,
) -> Router {
    Router::new()
        .route(
            "/api/v1/outputs",
            get(list_outputs)
                .delete(delete_output)
                .fallback(method_not_allowed),
        )
        .route(
            "/api/v1/outputs/file",
            get(output_file).fallback(method_not_allowed),
        )
        .route(
            "/api/v1/outputs/thumb",
            get(output_thumb).fallback(method_not_allowed),
        )
        .route(
            "/api/v1/outputs/zip",
            get(output_zip).fallback(method_not_allowed),
        )
        .route(
            "/api/v1/library",
            get(list_library)
                .delete(delete_model)
                .fallback(method_not_allowed),
        )
        .route(
            "/api/v1/library/rename",
            post(rename_model).fallback(method_not_allowed),
        )
        .with_state(FileStorage::new(output_path, state_dir, categories))
}

#[derive(Deserialize)]
struct OutputQuery {
    path: Option<String>,
    page: Option<u32>,
}

#[derive(Deserialize)]
struct OutputPath {
    path: String,
}

#[derive(Deserialize)]
struct LibraryQuery {
    category: String,
    name: Option<String>,
}

async fn list_outputs(
    State(storage): State<FileStorage>,
    query: Result<Query<OutputQuery>, QueryRejection>,
) -> Result<Json<OutputPage>, RequestError> {
    let Query(query) = query.map_err(|_| RequestError::BadRequest)?;
    let folder = query
        .path
        .filter(|value| !value.is_empty())
        .map(|value| path(&value))
        .transpose()?;
    let page = query.page.unwrap_or(1);
    if page == 0 {
        return Err(RequestError::BadRequest);
    }
    let files = BrowseFiles(&storage)
        .execute(FileScope::Outputs, folder.as_ref())
        .await?;
    let total_pages = u32::try_from(files.len().div_ceil(PAGE_SIZE)).unwrap_or(u32::MAX);
    let start = (page as usize - 1).saturating_mul(PAGE_SIZE);
    let items = files
        .into_iter()
        .skip(start)
        .take(PAGE_SIZE)
        .map(output_dto)
        .collect();
    Ok(Json(OutputPage {
        items,
        page,
        total_pages,
    }))
}

async fn output_file(
    State(storage): State<FileStorage>,
    query: Result<Query<OutputPath>, QueryRejection>,
    headers: HeaderMap,
) -> Result<Response, RequestError> {
    let path = output_path(query)?;
    let mut output = storage.output(&path).await?;
    let range = match headers.get(header::RANGE) {
        Some(value) => Some(
            value
                .to_str()
                .ok()
                .and_then(|value| file_range(value, output.size))
                .ok_or(RequestError::InvalidRange(output.size))?,
        ),
        None => None,
    };
    let content_type = outputs::MediaKind::classify(basename(&path)).1;
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT_RANGES, "bytes");
    if content_type == "application/octet-stream" {
        response = response.header(header::CONTENT_DISPOSITION, "attachment");
    }
    let length = if let Some((start, end)) = range {
        output
            .file
            .seek(io::SeekFrom::Start(start))
            .await
            .map_err(|_| RequestError::Storage(FileError::Io))?;
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{}", output.size),
        );
        end - start + 1
    } else {
        output.size
    };
    let bytes = stream::try_unfold(output.file.take(length), |mut reader| async move {
        let mut chunk = vec![0; FILE_CHUNK];
        let length = reader.read(&mut chunk).await?;
        chunk.truncate(length);
        Ok::<_, io::Error>((length != 0).then_some((chunk, reader)))
    });
    Ok(response
        .header(header::CONTENT_LENGTH, length)
        .body(Body::from_stream(bytes))
        .expect("valid file response"))
}

async fn output_thumb(
    State(storage): State<FileStorage>,
    query: Result<Query<OutputPath>, QueryRejection>,
) -> Result<Response, RequestError> {
    let path = output_path(query)?;
    let bytes = storage.thumbnail(&path).await?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}

async fn output_zip(State(storage): State<FileStorage>) -> Result<Response, RequestError> {
    let archive = storage.archive().await.map_err(|error| match error {
        FileError::Missing => RequestError::NoOutputs,
        error => error.into(),
    })?;
    let body = stream::unfold(archive.chunks, |mut chunks| async move {
        chunks.recv().await.map(|chunk| (chunk, chunks))
    });
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!(r#"attachment; filename="{}""#, archive.filename),
        )
        .body(Body::from_stream(body))
        .expect("valid ZIP response"))
}

async fn delete_output(
    State(storage): State<FileStorage>,
    query: Result<Query<OutputPath>, QueryRejection>,
) -> Result<StatusCode, RequestError> {
    let path = output_path(query)?;
    DeleteFile(&storage)
        .execute(FileScope::Outputs, &path)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_library(
    State(storage): State<FileStorage>,
    query: Result<Query<LibraryQuery>, QueryRejection>,
) -> Result<Json<Vec<ModelFile>>, RequestError> {
    let Query(query) = query.map_err(|_| RequestError::BadRequest)?;
    let category = category(&query.category)?;
    let files = BrowseFiles(&storage)
        .execute(FileScope::Library(&category), None)
        .await?;
    Ok(Json(files.into_iter().map(model_dto).collect()))
}

async fn delete_model(
    State(storage): State<FileStorage>,
    query: Result<Query<LibraryQuery>, QueryRejection>,
) -> Result<StatusCode, RequestError> {
    let Query(query) = query.map_err(|_| RequestError::BadRequest)?;
    let category = category(&query.category)?;
    let path = path(query.name.as_deref().ok_or(RequestError::BadRequest)?)?;
    DeleteFile(&storage)
        .execute(FileScope::Library(&category), &path)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn rename_model(
    State(storage): State<FileStorage>,
    body: Result<Json<RenameModelRequest>, JsonRejection>,
) -> Result<Json<ModelFile>, RequestError> {
    let Json(request) = body.map_err(|_| RequestError::BadRequest)?;
    let category = category(&request.category)?;
    let path = path(&request.name)?;
    let new_name = SafeName::new(request.new_name).map_err(|_| RequestError::BadRequest)?;
    let file = RenameModel(&storage)
        .execute(&category, &path, &new_name)
        .await?;
    Ok(Json(model_dto(file)))
}

fn output_path(
    query: Result<Query<OutputPath>, QueryRejection>,
) -> Result<RelativePath, RequestError> {
    path(&query.map_err(|_| RequestError::BadRequest)?.path)
}

fn path(value: &str) -> Result<RelativePath, RequestError> {
    RelativePath::new(value).map_err(|_| RequestError::BadRequest)
}

fn category(value: &str) -> Result<Category, RequestError> {
    Category::new(value).map_err(|_| RequestError::BadRequest)
}

fn basename(path: &RelativePath) -> &str {
    path.segments()
        .last()
        .expect("RelativePath is non-empty")
        .as_str()
}

fn output_dto(info: FileInfo) -> OutputFile {
    let name = basename(&info.path).to_owned();
    let kind = match outputs::MediaKind::classify(&name).0 {
        outputs::MediaKind::Image => MediaKind::Image,
        outputs::MediaKind::Video => MediaKind::Video,
        outputs::MediaKind::Audio => MediaKind::Audio,
        outputs::MediaKind::Other => MediaKind::Other,
    };
    OutputFile {
        path: info.path.to_string(),
        name,
        size: info.size,
        mtime_ms: info.mtime_ms,
        kind,
    }
}

fn model_dto(info: FileInfo) -> ModelFile {
    ModelFile {
        name: info.path.to_string(),
        size: info.size,
        mtime_ms: info.mtime_ms,
    }
}

fn file_range(header: &str, size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let (start, end) = header.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let count: u64 = end.parse().ok()?;
        return (count > 0).then(|| (size.saturating_sub(count), size - 1));
    }
    let start: u64 = start.parse().ok()?;
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    (start <= end).then_some((start, end))
}

fn range_not_satisfiable(size: u64) -> Response {
    let mut response = error_response(
        StatusCode::RANGE_NOT_SATISFIABLE,
        "invalid_range",
        "Requested byte range is unavailable.",
    );
    response.headers_mut().insert(
        header::CONTENT_RANGE,
        format!("bytes */{size}").parse().unwrap(),
    );
    response
}

enum RequestError {
    BadRequest,
    NoOutputs,
    InvalidRange(u64),
    Storage(FileError),
}

impl From<FileError> for RequestError {
    fn from(error: FileError) -> Self {
        Self::Storage(error)
    }
}

impl IntoResponse for RequestError {
    fn into_response(self) -> Response {
        match self {
            Self::BadRequest => error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Invalid file request.",
            ),
            Self::NoOutputs => error_response(
                StatusCode::NOT_FOUND,
                "no_outputs",
                "No outputs to download.",
            ),
            Self::InvalidRange(size) => range_not_satisfiable(size),
            Self::Storage(error) => file_error(error),
        }
    }
}

fn file_error(error: FileError) -> Response {
    match error {
        FileError::Missing => not_found(),
        FileError::Conflict => error_response(
            StatusCode::CONFLICT,
            "name_conflict",
            "A file already has that name.",
        ),
        FileError::Io => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Could not access file.",
        ),
    }
}

#[cfg(test)]
mod tests;
