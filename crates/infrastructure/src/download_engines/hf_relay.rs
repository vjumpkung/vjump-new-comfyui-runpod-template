//! aria2 resends custom headers after redirects. The per-transfer loopback
//! endpoint delivers the bytes itself and never redirects an aria2 request.

use std::{io, sync::Arc};

use futures_util::TryStreamExt;
use http_body_util::{BodyExt, Empty, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Frame, Incoming},
    header::{
        ACCEPT_ENCODING, ACCEPT_RANGES, AUTHORIZATION, CONNECTION, CONTENT_ENCODING,
        CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, LOCATION, RANGE,
    },
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use percent_encoding::percent_decode_str;
use reqwest::{Client, Url};
use tokio::{
    net::TcpListener,
    task::{JoinHandle, JoinSet},
};

use super::{Redactor, random_hex};

type Body = UnsyncBoxBody<Bytes, reqwest::Error>;

pub(super) struct Relay {
    task: JoinHandle<()>,
    pub url: String,
}

impl Relay {
    pub async fn start(client: Client, url: Url, redactor: Arc<Redactor>) -> io::Result<Self> {
        if !is_hf_origin(&url) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let path = format!("/{}", random_hex::<32>()?);
        let local_url = format!("http://{}{path}", listener.local_addr()?);
        redactor.register_secret(&local_url);
        redactor.register_secret(&path);
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                while connections.try_join_next().is_some() {}
                let client = client.clone();
                let url = url.clone();
                let path = path.clone();
                let redactor = Arc::clone(&redactor);
                connections.spawn(async move {
                    let service = service_fn(|request: Request<Incoming>| async {
                        let response = if request.uri().path() == path
                            && matches!(*request.method(), Method::GET | Method::HEAD)
                        {
                            download(&client, url.clone(), request, &redactor).await
                        } else {
                            empty(StatusCode::NOT_FOUND)
                        };
                        Ok::<_, std::convert::Infallible>(response)
                    });
                    let _ = http1::Builder::new()
                        .keep_alive(false)
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Ok(Self {
            task,
            url: local_url,
        })
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn download(
    client: &Client,
    mut url: Url,
    request: Request<Incoming>,
    redactor: &Redactor,
) -> Response<Body> {
    let mut authorization = request.headers().get(AUTHORIZATION);
    let token = authorization
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    for _ in 0..=8 {
        let mut upstream = client
            .request(request.method().clone(), url.clone())
            .header(ACCEPT_ENCODING, "identity");
        if let Some(range) = request.headers().get(RANGE) {
            upstream = upstream.header(RANGE, range.clone());
        }
        if let Some(value) = authorization {
            let mut value = value.clone();
            value.set_sensitive(true);
            upstream = upstream.header(AUTHORIZATION, value);
        }
        let Ok(response) = upstream.send().await else {
            return empty(StatusCode::BAD_GATEWAY);
        };
        if response.status().is_redirection() {
            let target = response
                .headers()
                .get(LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| url.join(location).ok());
            let Some(mut target) = target.filter(valid_https) else {
                return empty(StatusCode::BAD_REQUEST);
            };
            target.set_fragment(None);
            if token.is_some_and(|token| {
                target.as_str().contains(token)
                    || percent_decode_str(target.as_str())
                        .decode_utf8_lossy()
                        .contains(token)
            }) {
                return empty(StatusCode::BAD_REQUEST);
            }
            if !may_forward_auth(&url, &target) {
                authorization = None;
            }
            if let Some(query) = target.query() {
                redactor.register_secret(target.as_str());
                redactor.register_secret(query);
            }
            url = target;
            continue;
        }

        let status = response.status();
        let mut builder = Response::builder()
            .status(status)
            .header(CONNECTION, "close");
        for name in [
            ACCEPT_RANGES,
            CONTENT_ENCODING,
            CONTENT_LENGTH,
            CONTENT_RANGE,
            CONTENT_TYPE,
        ] {
            if let Some(value) = response.headers().get(&name) {
                builder = builder.header(name, value);
            }
        }
        let stream = response.bytes_stream().map_ok(Frame::data);
        return builder
            .body(StreamBody::new(stream).boxed_unsync())
            .unwrap_or_else(|_| empty(StatusCode::BAD_GATEWAY));
    }
    empty(StatusCode::BAD_REQUEST)
}

fn valid_https(url: &Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
}

fn is_hf_origin(url: &Url) -> bool {
    valid_https(url)
        && url.port().is_none()
        && matches!(url.host_str(), Some("huggingface.co" | "hf.co"))
}

fn may_forward_auth(source: &Url, target: &Url) -> bool {
    is_hf_origin(target) && source.origin() == target.origin()
}

fn empty(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(Empty::new().map_err(|never| match never {}).boxed_unsync());
    *response.status_mut() = status;
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_only_follow_same_origin_https_hub_redirects() {
        let origin = Url::parse("https://huggingface.co/owner/repo/resolve/main/file").unwrap();
        assert!(may_forward_auth(&origin, &origin.join("../other").unwrap()));
        for location in [
            "https://hf.co/owner/repo",
            "https://cdn-lfs.huggingface.co/blob",
            "https://huggingface.co.attacker.example/file",
            "https://huggingface.co:8443/file",
            "http://huggingface.co/file",
            "https://user@huggingface.co/file",
        ] {
            assert!(!may_forward_auth(&origin, &Url::parse(location).unwrap()));
        }
    }
}
