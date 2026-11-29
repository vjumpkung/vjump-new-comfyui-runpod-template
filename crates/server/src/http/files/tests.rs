use std::{fs, path::Path};

use axum::{
    body::to_bytes,
    http::{Method, Request},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;

fn fixture(root: &Path) -> Router {
    routes(
        root.join("outputs"),
        root.join("state"),
        Arc::new(CategoryMap::new(&root.join("comfy"), &root.join("models"))),
    )
}

async fn request(router: &Router, method: Method, path: &str, json: Value) -> Response {
    router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn body(response: Response) -> Vec<u8> {
    to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec()
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&body(response).await).unwrap()
}

#[tokio::test]
async fn gallery_lists_pages_streams_a_range_and_removes_a_file() {
    let temp = tempfile::tempdir().unwrap();
    let outputs = temp.path().join("outputs");
    fs::create_dir_all(outputs.join("nested")).unwrap();
    fs::write(outputs.join("nested").join("a.mp4"), "abcdefgh").unwrap();
    for index in 0..PAGE_SIZE {
        fs::write(outputs.join("nested").join(format!("b{index:02}.png")), "").unwrap();
    }
    let router = fixture(temp.path());
    let response = request(
        &router,
        Method::GET,
        "/api/v1/outputs?path=nested&page=2",
        Value::Null,
    )
    .await;
    let page = json_body(response).await;
    assert_eq!(page["page"], 2);
    assert_eq!(page["total_pages"], 2);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);

    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/outputs/file?path=nested%2Fa.mp4")
                .header(header::RANGE, "bytes=2-4")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "video/mp4");
    assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 2-4/8");
    assert_eq!(body(response).await, b"cde");

    let response = request(
        &router,
        Method::DELETE,
        "/api/v1/outputs?path=nested%2Fa.mp4",
        Value::Null,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(!outputs.join("nested").join("a.mp4").exists());
}

#[tokio::test]
async fn missing_archive_and_invalid_path_have_error_envelopes() {
    let temp = tempfile::tempdir().unwrap();
    let router = fixture(temp.path());
    let response = request(&router, Method::GET, "/api/v1/outputs/zip", Value::Null).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_body(response).await["error"]["code"], "no_outputs");
    let response = request(
        &router,
        Method::GET,
        "/api/v1/outputs/file?path=%2e%2e%2fprivate",
        Value::Null,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json_body(response).await["error"]["code"], "bad_request");
}

#[tokio::test]
async fn library_renames_without_replacement_and_excludes_download_staging() {
    let temp = tempfile::tempdir().unwrap();
    let category = temp.path().join("models").join("loras");
    fs::create_dir_all(category.join("nested")).unwrap();
    fs::create_dir_all(category.join(".vjm-staging")).unwrap();
    fs::write(category.join("nested").join("a.safetensors"), "first").unwrap();
    fs::write(category.join("nested").join("b.safetensors"), "second").unwrap();
    fs::write(category.join(".vjm-staging").join("pending"), "partial").unwrap();
    let router = fixture(temp.path());
    let response = request(
        &router,
        Method::GET,
        "/api/v1/library?category=loras",
        Value::Null,
    )
    .await;
    let files = json_body(response).await;
    assert_eq!(files.as_array().unwrap().len(), 2);
    assert_eq!(files[0]["name"], "nested/a.safetensors");

    let rename = |new_name: &str| {
        json!({
            "category": "loras",
            "name": "nested/a.safetensors",
            "new_name": new_name
        })
    };
    let response = request(
        &router,
        Method::POST,
        "/api/v1/library/rename",
        rename("b.safetensors"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        fs::read(category.join("nested/b.safetensors")).unwrap(),
        b"second"
    );

    let response = request(
        &router,
        Method::POST,
        "/api/v1/library/rename",
        rename("renamed.safetensors"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        json_body(response).await["name"],
        "nested/renamed.safetensors"
    );
    assert_eq!(
        fs::read(category.join("nested/renamed.safetensors")).unwrap(),
        b"first"
    );

    let response = request(
        &router,
        Method::DELETE,
        "/api/v1/library?category=loras&name=.vjm-staging%2Fpending",
        Value::Null,
    )
    .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(category.join(".vjm-staging/pending").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn output_symlinks_allow_in_root_files_and_skip_escapes() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let outputs = temp.path().join("outputs");
    fs::create_dir(&outputs).unwrap();
    fs::write(temp.path().join("private"), "outside").unwrap();
    fs::write(outputs.join("good.png"), "inside").unwrap();
    symlink(temp.path().join("private"), outputs.join("escape")).unwrap();
    symlink(outputs.join("good.png"), outputs.join("alias.png")).unwrap();
    symlink(&outputs, outputs.join("cycle")).unwrap();
    let router = fixture(temp.path());
    let response = request(&router, Method::GET, "/api/v1/outputs", Value::Null).await;
    let page = json_body(response).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    for method in [Method::GET, Method::DELETE] {
        let path = if method == Method::GET {
            "/api/v1/outputs/file?path=escape"
        } else {
            "/api/v1/outputs?path=escape"
        };
        assert_eq!(
            request(&router, method, path, Value::Null).await.status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(fs::read(temp.path().join("private")).unwrap(), b"outside");
}
