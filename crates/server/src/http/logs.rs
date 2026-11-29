//! Snapshot and whole-file download routes for the combined program log.

use std::{collections::HashMap, io, sync::Arc};

use axum::{
    Json,
    body::Body,
    extract::{Query, State, rejection::QueryRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use contracts::v1::{LogLine, LogsResponse};
use futures_util::stream;
use infrastructure::program_log::{ProgramLog, ProgramLogLine};

use super::error_response;

pub(super) async fn snapshot(
    State(log): State<Arc<ProgramLog>>,
    query: Result<Query<HashMap<String, String>>, QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return invalid_query();
    };
    let after_seq = query.get("after_seq").map(|seq| seq.parse()).transpose();
    let limit = query.get("limit").map(|limit| limit.parse()).transpose();
    let (Ok(after_seq), Ok(limit)) = (after_seq, limit) else {
        return invalid_query();
    };

    let page = log.snapshot(after_seq, limit);
    Json(LogsResponse {
        lines: page.lines.into_iter().map(present_line).collect(),
        next_seq: page.next_seq,
        first_seq: page.first_seq,
    })
    .into_response()
}

fn invalid_query() -> Response {
    error_response(
        StatusCode::BAD_REQUEST,
        "bad_request",
        "Log query parameters must be nonnegative integers.",
    )
}

pub(super) async fn download(State(log): State<Arc<ProgramLog>>) -> Response {
    let download = match log.download().await {
        Ok(download) => download,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return error_response(StatusCode::NOT_FOUND, "not_found", "Program log not found.");
        }
        Err(error) => {
            tracing::warn!(%error, "could not open PROGRAM_LOG for download");
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Could not open the program log.",
            );
        }
    };

    let body = Body::from_stream(stream::try_unfold(download, |mut download| async move {
        let chunk = download.next_chunk().await?;
        Ok::<_, io::Error>(chunk.map(|chunk| (chunk, download)))
    }));
    (
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"comfy.log\"",
            ),
        ],
        body,
    )
        .into_response()
}

pub(super) fn present_line(line: ProgramLogLine) -> LogLine {
    LogLine {
        seq: line.seq,
        ts_ms: line.ts_ms,
        text: line.text,
        replace_last: line.replace_last,
    }
}
