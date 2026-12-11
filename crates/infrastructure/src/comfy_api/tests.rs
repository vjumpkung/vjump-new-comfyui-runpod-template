use std::sync::{Arc, Mutex};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    task::JoinHandle,
};

use super::*;

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    target: String,
    headers: String,
    body: Vec<u8>,
}

/// A fake ComfyUI on a loopback port. Each connection answers one request and closes.
struct Fixture {
    port: u16,
    requests: Arc<Mutex<Vec<Recorded>>>,
    task: JoinHandle<()>,
}

impl Fixture {
    async fn start(handler: impl Fn(&Recorded) -> Vec<u8> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut reader = BufReader::new(stream);
                let recorded = read_request(&mut reader).await;
                let reply = handler(&recorded);
                seen.lock().unwrap().push(recorded);
                let mut stream = reader.into_inner();
                let _ = stream.write_all(&reply).await;
                let _ = stream.shutdown().await;
            }
        });
        Self {
            port,
            requests,
            task,
        }
    }

    fn api(&self) -> ComfyApi {
        ComfyApi::new(self.port).unwrap()
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_request(reader: &mut BufReader<tokio::net::TcpStream>) -> Recorded {
    let mut head = String::new();
    loop {
        let length = head.len();
        if reader.read_line(&mut head).await.unwrap() == 0 || &head[length..] == "\r\n" {
            break;
        }
    }
    let mut request_line = head.lines().next().unwrap_or_default().split(' ');
    let method = request_line.next().unwrap_or_default().to_owned();
    let target = request_line.next().unwrap_or_default().to_owned();
    let headers = head.to_ascii_lowercase();
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok());
    let mut body = Vec::new();
    if let Some(length) = length {
        body.resize(length, 0);
        reader.read_exact(&mut body).await.unwrap();
    } else if headers.contains("transfer-encoding: chunked") {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).await.unwrap();
            let size = usize::from_str_radix(size.trim(), 16).unwrap();
            let mut chunk = vec![0; size + 2];
            reader.read_exact(&mut chunk).await.unwrap();
            if size == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..size]);
        }
    }
    Recorded {
        method,
        target,
        headers,
        body,
    }
}

fn response(status: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut reply = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {content_type}\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    reply.extend_from_slice(body);
    reply
}

fn json_ok(body: &Value) -> Vec<u8> {
    response("200 OK", "application/json", body.to_string().as_bytes())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[tokio::test]
async fn read_endpoints_hit_their_paths_and_encode_segments_and_queries() {
    let fixture = Fixture::start(|_| json_ok(&json!({"ok": true}))).await;
    let api = fixture.api();
    api.system_stats().await.unwrap();
    api.queue().await.unwrap();
    api.object_info().await.unwrap();
    api.object_info_class("KSampler (Advanced)/x")
        .await
        .unwrap();
    api.models().await.unwrap();
    api.models_in("checkpoints").await.unwrap();
    api.history("abc-123").await.unwrap();
    let targets: Vec<_> = fixture
        .requests()
        .into_iter()
        .map(|request| {
            assert_eq!(request.method, "GET");
            request.target
        })
        .collect();
    assert_eq!(
        targets,
        [
            "/system_stats",
            "/queue",
            "/object_info",
            "/object_info/KSampler%20(Advanced)%2Fx",
            "/models",
            "/models/checkpoints",
            "/history/abc-123",
        ]
    );
}

#[tokio::test]
async fn queue_prompt_posts_the_prompt_with_its_client_id() {
    let fixture = Fixture::start(|_| json_ok(&json!({"prompt_id": "p1", "number": 3}))).await;
    let answer = fixture
        .api()
        .queue_prompt(json!({"1": {"class_type": "KSampler"}}), "client-x")
        .await
        .unwrap();
    assert_eq!(answer["prompt_id"], "p1");
    let request = &fixture.requests()[0];
    assert_eq!(
        (request.method.as_str(), request.target.as_str()),
        ("POST", "/prompt")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({"prompt": {"1": {"class_type": "KSampler"}}, "client_id": "client-x"})
    );
}

#[tokio::test]
async fn a_400_from_prompt_is_rejected_with_the_node_errors() {
    let body = json!({
        "error": {"type": "prompt_outputs_failed_validation"},
        "node_errors": {"3": {"errors": [{"type": "value_not_in_list"}]}},
    });
    let fixture = Fixture::start(move |_| {
        response(
            "400 Bad Request",
            "application/json",
            body.to_string().as_bytes(),
        )
    })
    .await;
    let error = fixture
        .api()
        .queue_prompt(json!({}), "c")
        .await
        .unwrap_err();
    let ComfyApiError::Rejected(rejection) = error else {
        panic!("expected a rejection, got {error:?}");
    };
    assert_eq!(
        rejection["node_errors"]["3"]["errors"][0]["type"],
        "value_not_in_list"
    );
}

#[tokio::test]
async fn a_400_without_json_stays_a_status_error() {
    let fixture = Fixture::start(|_| response("400 Bad Request", "text/plain", b"nope")).await;
    let error = fixture
        .api()
        .queue_prompt(json!({}), "c")
        .await
        .unwrap_err();
    assert_eq!(
        error,
        ComfyApiError::Status {
            status: 400,
            body: "nope".to_owned()
        }
    );
}

#[tokio::test]
async fn non_success_statuses_map_to_status_errors_and_bad_json_to_invalid() {
    let fixture = Fixture::start(|request| match request.target.as_str() {
        "/queue" => response("500 Internal Server Error", "text/plain", b"boom"),
        "/system_stats" => response("200 OK", "application/json", b"not json"),
        "/interrupt" | "/free" => response("503 Service Unavailable", "text/plain", b"busy"),
        _ => response("404 Not Found", "text/plain", b"missing"),
    })
    .await;
    let api = fixture.api();
    assert_eq!(
        api.queue().await.unwrap_err(),
        ComfyApiError::Status {
            status: 500,
            body: "boom".to_owned()
        }
    );
    assert_eq!(
        api.system_stats().await.unwrap_err(),
        ComfyApiError::Invalid
    );
    assert!(matches!(
        api.history("x").await.unwrap_err(),
        ComfyApiError::Status { status: 404, .. }
    ));
    assert!(matches!(
        api.interrupt().await.unwrap_err(),
        ComfyApiError::Status { status: 503, .. }
    ));
    assert!(matches!(
        api.free(true, true).await.unwrap_err(),
        ComfyApiError::Status { status: 503, .. }
    ));
}

#[tokio::test]
async fn a_refused_connection_is_unreachable() {
    let port = {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        listener.local_addr().unwrap().port()
    };
    let error = ComfyApi::new(port).unwrap().queue().await.unwrap_err();
    assert_eq!(error, ComfyApiError::Unreachable);
}

#[tokio::test]
async fn view_sends_the_query_and_returns_bytes_with_the_content_type() {
    let fixture = Fixture::start(|_| response("200 OK", "image/webp", b"RIFFdata")).await;
    let (bytes, content_type) = fixture
        .api()
        .view("a b.png", "sub/dir", "output", Some("webp;90"), 1024)
        .await
        .unwrap();
    assert_eq!(
        (bytes.as_slice(), content_type.as_str()),
        (&b"RIFFdata"[..], "image/webp")
    );
    assert_eq!(
        fixture.requests()[0].target,
        "/view?filename=a+b.png&subfolder=sub%2Fdir&type=output&preview=webp%3B90"
    );
    let (_, _) = fixture
        .api()
        .view("a.png", "", "input", None, 1024)
        .await
        .unwrap();
    assert_eq!(
        fixture.requests()[1].target,
        "/view?filename=a.png&subfolder=&type=input"
    );
}

#[tokio::test]
async fn view_over_the_cap_is_too_large_by_declared_and_by_streamed_length() {
    let declared = Fixture::start(|_| response("200 OK", "image/png", &[7; 100])).await;
    assert_eq!(
        declared
            .api()
            .view("a.png", "", "output", None, 10)
            .await
            .unwrap_err(),
        ComfyApiError::TooLarge { limit: 10 }
    );
    // No Content-Length: the body ends when the connection closes.
    let streamed = Fixture::start(|_| {
        let mut reply = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        reply.extend_from_slice(&[7; 100]);
        reply
    })
    .await;
    assert_eq!(
        streamed
            .api()
            .view("a.png", "", "output", None, 10)
            .await
            .unwrap_err(),
        ComfyApiError::TooLarge { limit: 10 }
    );
    let (bytes, _) = streamed
        .api()
        .view("a.png", "", "output", None, 100)
        .await
        .unwrap();
    assert_eq!(bytes.len(), 100);
}

#[tokio::test]
async fn view_of_a_missing_file_is_a_404_status_error() {
    let fixture = Fixture::start(|_| response("404 Not Found", "text/plain", b"")).await;
    let error = fixture
        .api()
        .view("a.png", "", "output", None, 10)
        .await
        .unwrap_err();
    assert!(matches!(error, ComfyApiError::Status { status: 404, .. }));
}

#[tokio::test]
async fn upload_image_sends_a_multipart_form_with_the_expected_fields() {
    let fixture =
        Fixture::start(|_| json_ok(&json!({"name": "pic.png", "subfolder": "", "type": "input"})))
            .await;
    let answer = fixture
        .api()
        .upload_image("pic.png", b"\x89PNG-bytes".to_vec(), true)
        .await
        .unwrap();
    assert_eq!(answer["name"], "pic.png");
    let request = &fixture.requests()[0];
    assert_eq!(
        (request.method.as_str(), request.target.as_str()),
        ("POST", "/upload/image")
    );
    assert!(
        request
            .headers
            .contains("content-type: multipart/form-data; boundary=")
    );
    for needle in [
        &b"name=\"image\"; filename=\"pic.png\""[..],
        b"\x89PNG-bytes",
        b"name=\"overwrite\"\r\n\r\ntrue",
        b"name=\"type\"\r\n\r\ninput",
    ] {
        assert!(
            contains(&request.body, needle),
            "{}",
            String::from_utf8_lossy(needle)
        );
    }
    fixture
        .api()
        .upload_image("pic.png", Vec::new(), false)
        .await
        .unwrap();
    assert!(contains(
        &fixture.requests()[1].body,
        b"name=\"overwrite\"\r\n\r\nfalse"
    ));
}

#[tokio::test]
async fn interrupt_and_free_post_to_their_endpoints() {
    let fixture = Fixture::start(|_| response("200 OK", "text/plain", b"")).await;
    let api = fixture.api();
    api.interrupt().await.unwrap();
    api.free(true, false).await.unwrap();
    let requests = fixture.requests();
    assert_eq!(
        (requests[0].method.as_str(), requests[0].target.as_str()),
        ("POST", "/interrupt")
    );
    assert_eq!(requests[1].target, "/free");
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[1].body).unwrap(),
        json!({"unload_models": true, "free_memory": false})
    );
}

#[tokio::test]
async fn a_json_body_over_the_cap_is_refused_before_it_is_read() {
    let mut reply = format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        MAX_JSON_BYTES + 1
    )
    .into_bytes();
    reply.extend_from_slice(b"{}");
    let fixture = Fixture::start(move |_| reply.clone()).await;
    assert_eq!(
        fixture.api().queue().await.unwrap_err(),
        ComfyApiError::TooLarge {
            limit: MAX_JSON_BYTES
        }
    );
}
