//! Typed client for the ComfyUI HTTP API on the loopback port (`COMFY_PORT`).
//!
//! Each method is one request. Bodies are size-capped, redirects and proxies are off, and the
//! caller decides what a failure means; nothing here retries.

#[cfg(test)]
mod tests;

use std::time::Duration;

use reqwest::{Client, Url, header, multipart};
use serde_json::{Value, json};
use thiserror::Error;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest JSON document accepted from ComfyUI (`/object_info` is the big one).
const MAX_JSON_BYTES: usize = 64 * 1024 * 1024;
/// Only a short excerpt of an error body is kept.
const MAX_ERROR_BYTES: usize = 16 * 1024;
const ERROR_EXCERPT_CHARS: usize = 500;

/// Why a ComfyUI call failed.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ComfyApiError {
    /// The connection failed or broke while reading.
    #[error("cannot reach ComfyUI")]
    Unreachable,
    /// ComfyUI did not answer within the request timeout.
    #[error("ComfyUI did not answer in time")]
    Timeout,
    /// ComfyUI answered with a non-success status.
    #[error("ComfyUI answered HTTP {status}: {body}")]
    Status {
        /// The HTTP status code.
        status: u16,
        /// A short excerpt of the response body.
        body: String,
    },
    /// ComfyUI refused a workflow (`POST /prompt` answered 400). Carries the parsed body,
    /// which holds `error` and `node_errors`.
    #[error("ComfyUI rejected the workflow")]
    Rejected(Value),
    /// The response is larger than the caller allows.
    #[error("the ComfyUI response is larger than {limit} bytes")]
    TooLarge {
        /// The cap that was exceeded, in bytes.
        limit: usize,
    },
    /// The response is not the JSON that was expected.
    #[error("ComfyUI sent an unexpected response")]
    Invalid,
}

/// HTTP client for one ComfyUI instance.
#[derive(Debug, Clone)]
pub struct ComfyApi {
    client: Client,
    base: String,
}

impl ComfyApi {
    /// Targets `http://127.0.0.1:{port}`.
    pub fn new(port: u16) -> Result<Self, ComfyApiError> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|_| ComfyApiError::Unreachable)?;
        Ok(Self {
            client,
            base: format!("http://127.0.0.1:{port}"),
        })
    }

    /// `GET /system_stats`.
    pub async fn system_stats(&self) -> Result<Value, ComfyApiError> {
        self.get_json(&["system_stats"]).await
    }

    /// `GET /queue`.
    pub async fn queue(&self) -> Result<Value, ComfyApiError> {
        self.get_json(&["queue"]).await
    }

    /// `GET /object_info`.
    pub async fn object_info(&self) -> Result<Value, ComfyApiError> {
        self.get_json(&["object_info"]).await
    }

    /// `GET /object_info/{class}`.
    pub async fn object_info_class(&self, class: &str) -> Result<Value, ComfyApiError> {
        self.get_json(&["object_info", class]).await
    }

    /// `GET /models`: the model folder names.
    pub async fn models(&self) -> Result<Value, ComfyApiError> {
        self.get_json(&["models"]).await
    }

    /// `GET /models/{folder}`: the files in one model folder.
    pub async fn models_in(&self, folder: &str) -> Result<Value, ComfyApiError> {
        self.get_json(&["models", folder]).await
    }

    /// `POST /prompt`. A 400 answer becomes [`ComfyApiError::Rejected`] so the caller can
    /// surface `node_errors`.
    pub async fn queue_prompt(
        &self,
        prompt: Value,
        client_id: &str,
    ) -> Result<Value, ComfyApiError> {
        let response = self
            .client
            .post(self.url(&["prompt"], &[]))
            .json(&json!({ "prompt": prompt, "client_id": client_id }))
            .send()
            .await
            .map_err(transport)?;
        let status = response.status();
        if status != reqwest::StatusCode::BAD_REQUEST {
            return Self::json(response).await;
        }
        let body = read_capped(response, MAX_JSON_BYTES).await?;
        match serde_json::from_slice(&body) {
            Ok(rejection) => Err(ComfyApiError::Rejected(rejection)),
            Err(_) => Err(ComfyApiError::Status {
                status: status.as_u16(),
                body: excerpt(&body),
            }),
        }
    }

    /// `GET /history/{prompt_id}`: `{}` until the prompt has finished.
    pub async fn history(&self, prompt_id: &str) -> Result<Value, ComfyApiError> {
        self.get_json(&["history", prompt_id]).await
    }

    /// `GET /view`: the bytes and content type of one output, input or temp file. A larger
    /// body than `cap` is [`ComfyApiError::TooLarge`]. `preview` is ComfyUI's `format;quality`
    /// form, for example `webp;90`.
    pub async fn view(
        &self,
        filename: &str,
        subfolder: &str,
        kind: &str,
        preview: Option<&str>,
        cap: usize,
    ) -> Result<(Vec<u8>, String), ComfyApiError> {
        let mut query = vec![
            ("filename", filename),
            ("subfolder", subfolder),
            ("type", kind),
        ];
        if let Some(preview) = preview {
            query.push(("preview", preview));
        }
        let response = self
            .client
            .get(self.url(&["view"], &query))
            .send()
            .await
            .map_err(transport)?;
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        if !response.status().is_success() {
            return Err(status_error(response).await);
        }
        Ok((read_capped(response, cap).await?, content_type))
    }

    /// `POST /upload/image` into the `input` folder.
    pub async fn upload_image(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        overwrite: bool,
    ) -> Result<Value, ComfyApiError> {
        let form = multipart::Form::new()
            .part(
                "image",
                multipart::Part::bytes(bytes).file_name(filename.to_owned()),
            )
            .text("overwrite", if overwrite { "true" } else { "false" })
            .text("type", "input");
        let response = self
            .client
            .post(self.url(&["upload", "image"], &[]))
            .multipart(form)
            .send()
            .await
            .map_err(transport)?;
        Self::json(response).await
    }

    /// `POST /interrupt`.
    pub async fn interrupt(&self) -> Result<(), ComfyApiError> {
        let response = self
            .client
            .post(self.url(&["interrupt"], &[]))
            .send()
            .await
            .map_err(transport)?;
        Self::empty(response).await
    }

    /// `POST /free`.
    pub async fn free(&self, unload_models: bool, free_memory: bool) -> Result<(), ComfyApiError> {
        let response = self
            .client
            .post(self.url(&["free"], &[]))
            .json(&json!({ "unload_models": unload_models, "free_memory": free_memory }))
            .send()
            .await
            .map_err(transport)?;
        Self::empty(response).await
    }

    /// Percent-encodes every path segment and query value.
    fn url(&self, segments: &[&str], query: &[(&str, &str)]) -> Url {
        let mut url = Url::parse(&self.base).expect("the loopback base URL is valid");
        url.path_segments_mut()
            .expect("an http URL has path segments")
            .pop_if_empty()
            .extend(segments);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url
    }

    async fn get_json(&self, segments: &[&str]) -> Result<Value, ComfyApiError> {
        let response = self
            .client
            .get(self.url(segments, &[]))
            .send()
            .await
            .map_err(transport)?;
        Self::json(response).await
    }

    async fn json(response: reqwest::Response) -> Result<Value, ComfyApiError> {
        if !response.status().is_success() {
            return Err(status_error(response).await);
        }
        let body = read_capped(response, MAX_JSON_BYTES).await?;
        serde_json::from_slice(&body).map_err(|_| ComfyApiError::Invalid)
    }

    async fn empty(response: reqwest::Response) -> Result<(), ComfyApiError> {
        if response.status().is_success() {
            Ok(())
        } else {
            Err(status_error(response).await)
        }
    }
}

fn transport(error: reqwest::Error) -> ComfyApiError {
    if error.is_timeout() {
        ComfyApiError::Timeout
    } else {
        ComfyApiError::Unreachable
    }
}

async fn status_error(response: reqwest::Response) -> ComfyApiError {
    let status = response.status().as_u16();
    let body = read_capped(response, MAX_ERROR_BYTES)
        .await
        .unwrap_or_default();
    ComfyApiError::Status {
        status,
        body: excerpt(&body),
    }
}

fn excerpt(body: &[u8]) -> String {
    String::from_utf8_lossy(body)
        .chars()
        .take(ERROR_EXCERPT_CHARS)
        .collect()
}

/// Reads at most `cap` bytes, checking the declared length first and the streamed length after.
async fn read_capped(
    mut response: reqwest::Response,
    cap: usize,
) -> Result<Vec<u8>, ComfyApiError> {
    let too_large = ComfyApiError::TooLarge { limit: cap };
    if response
        .content_length()
        .is_some_and(|length| length > cap as u64)
    {
        return Err(too_large);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if chunk.len() > cap - body.len() {
            return Err(too_large);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
