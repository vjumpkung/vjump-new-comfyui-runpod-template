//! The CLI clients: thin callers of the loopback control port (FR-BE-CFG-1).
//!
//! They print one result line and exit 0 on a 2xx answer. Otherwise they print
//! `error: <code>` and exit 1, where the code is the v1 envelope code, or the code of the
//! status (`04-contracts.md` section 1) when there is no envelope, or `unavailable` when the
//! server cannot be reached.

use std::{process::ExitCode, time::Duration};

use contracts::v1::ErrorEnvelope;
use infrastructure::config::manager_internal_port_from_vars;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

/// One call on the loopback control port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// `POST /internal/v1/runtime/start`.
    RuntimeStart,
    /// `POST /internal/v1/runtime/stop`.
    RuntimeStop,
    /// `POST /internal/v1/runtime/restart`.
    RuntimeRestart,
    /// `GET /internal/v1/runtime/status`.
    RuntimeStatus,
    /// `POST /internal/v1/downloads/import` with `{"url": ...}`.
    DownloadsImport {
        /// URL of the resource list.
        url: String,
    },
}

/// What the CLI prints and returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Process exit code: 0 on success, 1 on failure.
    pub exit_code: u8,
    /// The single result line (without a trailing newline).
    pub line: String,
}

impl Outcome {
    fn success(line: String) -> Self {
        Self { exit_code: 0, line }
    }

    fn failure(code: &str) -> Self {
        Self {
            exit_code: 1,
            line: format!("error: {code}"),
        }
    }
}

/// Runs the client command against `127.0.0.1:port`, reading the port from
/// `MANAGER_INTERNAL_PORT` only: an unrelated bad key must not break `comfy stop`.
pub async fn run(call: Call) -> ExitCode {
    let port = match manager_internal_port_from_vars(std::env::vars_os()) {
        Ok(port) => port,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let outcome = run_client(port, &call).await;
    if outcome.exit_code == 0 {
        println!("{}", outcome.line);
    } else {
        eprintln!("{}", outcome.line);
    }
    ExitCode::from(outcome.exit_code)
}

/// Performs `call` against `http://127.0.0.1:{port}` and returns what to print.
pub async fn run_client(port: u16, call: &Call) -> Outcome {
    let Ok(client) = Client::builder()
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .build()
    else {
        return Outcome::failure("internal");
    };
    let base = format!("http://127.0.0.1:{port}/internal/v1");
    let request = match call {
        Call::RuntimeStart => client.post(format!("{base}/runtime/start")),
        Call::RuntimeStop => client.post(format!("{base}/runtime/stop")),
        Call::RuntimeRestart => client.post(format!("{base}/runtime/restart")),
        Call::RuntimeStatus => client.get(format!("{base}/runtime/status")),
        Call::DownloadsImport { url } => client
            .post(format!("{base}/downloads/import"))
            .json(&json!({ "url": url })),
    };
    let Ok(response) = request.send().await else {
        return Outcome::failure("unavailable");
    };
    let status = response.status();
    let Ok(body) = response.text().await else {
        return Outcome::failure("unavailable");
    };
    if status.is_success() {
        Outcome::success(success_line(&body))
    } else {
        Outcome::failure(&error_code(status, &body))
    }
}

/// The body as one line of compact JSON, `ok` for an empty body.
fn success_line(body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        return "ok".to_owned();
    }
    match serde_json::from_str::<Value>(body) {
        Ok(value) => value.to_string(),
        Err(_) => body.split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

fn error_code(status: StatusCode, body: &str) -> String {
    if let Ok(envelope) = serde_json::from_str::<ErrorEnvelope>(body) {
        return envelope.error.code;
    }
    match status.as_u16() {
        400 => "bad_request",
        401 => "unauthorized",
        404 => "not_found",
        409 => "conflict",
        413 => "payload_too_large",
        422 => "invalid",
        429 => "rate_limited",
        502 => "upstream",
        503 => "unavailable",
        _ => "internal",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use axum::{
        Json, Router,
        body::Bytes,
        http::StatusCode as AxumStatus,
        routing::{get, post},
    };
    use tokio::net::TcpListener;

    use crate::http::error_response;

    use super::*;

    /// Serves `router` on an ephemeral loopback port and returns the port.
    async fn serve(router: Router) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        port
    }

    async fn call_status(router: Router) -> Outcome {
        run_client(serve(router).await, &Call::RuntimeStatus).await
    }

    fn at_status(path: &'static str, handler: axum::routing::MethodRouter) -> Router {
        Router::new().route(path, handler)
    }

    #[tokio::test]
    async fn a_2xx_json_body_is_printed_as_one_compact_line() {
        let router = at_status(
            "/internal/v1/runtime/status",
            get(|| async {
                (
                    AxumStatus::OK,
                    "{\n  \"state\": \"running\",\n  \"pid\": 7\n}\n",
                )
            }),
        );
        let outcome = call_status(router).await;
        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.line, r#"{"pid":7,"state":"running"}"#);
    }

    #[tokio::test]
    async fn an_empty_2xx_body_prints_ok() {
        let router = Router::new().route(
            "/internal/v1/runtime/start",
            post(|| async { AxumStatus::ACCEPTED }),
        );
        let outcome = run_client(serve(router).await, &Call::RuntimeStart).await;
        assert_eq!(outcome, Outcome::success("ok".to_owned()));
    }

    #[tokio::test]
    async fn a_non_json_2xx_body_is_collapsed_to_one_line() {
        let router = at_status(
            "/internal/v1/runtime/status",
            get(|| async { "running\n  fine\n" }),
        );
        let outcome = call_status(router).await;
        assert_eq!(outcome, Outcome::success("running fine".to_owned()));
    }

    #[tokio::test]
    async fn a_404_envelope_prints_its_code() {
        // The manager itself answers this for unknown internal routes in PH1.
        let router = Router::new().fallback(|| async {
            error_response(AxumStatus::NOT_FOUND, "not_found", "Resource not found.")
        });
        let outcome = call_status(router).await;
        assert_eq!(outcome, Outcome::failure("not_found"));
        assert_eq!(outcome.line, "error: not_found");
        assert_eq!(outcome.exit_code, 1);
    }

    #[tokio::test]
    async fn an_envelope_code_wins_over_the_status_mapping() {
        let router = at_status(
            "/internal/v1/runtime/stop",
            post(|| async { error_response(AxumStatus::CONFLICT, "busy", "The gate is held.") }),
        );
        let outcome = run_client(serve(router).await, &Call::RuntimeStop).await;
        assert_eq!(outcome.line, "error: busy");
    }

    #[tokio::test]
    async fn bare_statuses_map_through_the_contract_table() {
        for (status, code) in [
            (400, "bad_request"),
            (401, "unauthorized"),
            (404, "not_found"),
            (409, "conflict"),
            (413, "payload_too_large"),
            (422, "invalid"),
            (429, "rate_limited"),
            (500, "internal"),
            (502, "upstream"),
            (503, "unavailable"),
            (418, "internal"),
        ] {
            let status = AxumStatus::from_u16(status).unwrap();
            let router = at_status(
                "/internal/v1/runtime/status",
                get(move || async move { status }),
            );
            let outcome = call_status(router).await;
            assert_eq!(outcome.line, format!("error: {code}"), "{status}");
            assert_eq!(outcome.exit_code, 1);
        }
    }

    #[tokio::test]
    async fn a_non_envelope_error_body_still_maps_by_status() {
        let router = at_status(
            "/internal/v1/runtime/status",
            get(|| async { (AxumStatus::SERVICE_UNAVAILABLE, "try later") }),
        );
        assert_eq!(call_status(router).await.line, "error: unavailable");
    }

    #[tokio::test]
    async fn a_refused_connection_is_unavailable() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let outcome = run_client(port, &Call::RuntimeRestart).await;
        assert_eq!(outcome, Outcome::failure("unavailable"));
    }

    #[tokio::test]
    async fn import_posts_the_url_as_json_to_the_import_route() {
        let router = at_status(
            "/internal/v1/downloads/import",
            post(|body: Bytes| async move {
                let received: Value = serde_json::from_slice(&body).unwrap();
                Json(json!({ "received": received }))
            }),
        );
        let call = Call::DownloadsImport {
            url: "https://example.test/list.json".to_owned(),
        };
        let outcome = run_client(serve(router).await, &call).await;
        assert_eq!(outcome.exit_code, 0);
        assert_eq!(
            outcome.line,
            r#"{"received":{"url":"https://example.test/list.json"}}"#
        );
    }

    #[test]
    fn success_and_error_helpers() {
        assert_eq!(success_line(""), "ok");
        assert_eq!(success_line("  \n"), "ok");
        assert_eq!(success_line("[1, 2]"), "[1,2]");
        assert_eq!(error_code(StatusCode::NOT_FOUND, ""), "not_found");
        assert_eq!(
            error_code(
                StatusCode::BAD_REQUEST,
                r#"{"error":{"code":"x_y","message":"m"}}"#
            ),
            "x_y"
        );
    }
}
