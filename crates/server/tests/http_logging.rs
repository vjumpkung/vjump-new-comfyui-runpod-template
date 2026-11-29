//! Runs in a separate test process so the tracing subscriber is installed before
//! any request-log call site is evaluated.

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use application::health::{BuildInfo, GetHealth};
use axum::{body::Body, http::Request};
use contracts::legacy::CheckCudaResponse;
use server::http::{AppState, public_router};
use tower::ServiceExt;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn requests_are_logged_with_id_method_path_status_and_latency() {
    let dir = tempfile::tempdir().unwrap();
    let state = Arc::new(AppState::new(
        GetHealth::new(BuildInfo {
            version: "9.9.9".to_owned(),
            commit: "test".to_owned(),
        }),
        || CheckCudaResponse {
            cuda: false,
            gpu_name: String::new(),
            pytorch_version: String::new(),
            runpod_id: String::new(),
            status: "NOT_RUNNING".to_owned(),
            ui: "COMFY".to_owned(),
        },
    ));
    let router = public_router(state, dir.path().to_owned());
    let capture = Capture::default();
    let writer = capture.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    for request in [
        Request::get("/api/v1/health?token=query-secret"),
        Request::post("/api/v1/health"),
    ] {
        router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
    }

    let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), 2, "{output}");
    let (get_line, post_line) = (lines[0], lines[1]);
    assert!(get_line.contains("DEBUG"), "{get_line}");
    assert!(post_line.contains("INFO"), "{post_line}");
    for (line, method, status) in [(get_line, "GET", "200"), (post_line, "POST", "405")] {
        assert!(line.contains(&format!("method={method}")), "{line}");
        assert!(line.contains("path=/api/v1/health "), "{line}");
        assert!(line.contains(&format!("status={status}")), "{line}");
        assert!(line.contains("latency_ms="), "{line}");
    }
    assert!(
        !output.contains("query-secret") && !output.contains("token="),
        "{output}"
    );
    let id = |line: &str| -> u64 {
        let rest = line.split("request_id=").nth(1).unwrap();
        rest.split_whitespace().next().unwrap().parse().unwrap()
    };
    assert!(id(post_line) > id(get_line));
}
