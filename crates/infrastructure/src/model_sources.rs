//! Provider detection, metadata resolution, and authenticated HTTP requests for PH3.

mod civitai;
mod hugging_face;
mod source_url;

#[cfg(test)]
mod tests;

use std::{sync::Arc, time::Duration};

use application::acquisition::{
    AdapterFailure, IdentifiedSource, PortFuture, ResolvedDownload, Resolver, TokenReason,
    TransferSource,
};
use domain::{
    acquisition::{FailureCode, Provider, SourceRef},
    shared::SafeName,
};
use percent_encoding::percent_decode_str;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, Url, header};
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::{
    credentials::{Credential, CredentialKind, Credentials},
    shared::redact::Redactor,
};

use hugging_face::HuggingFaceRepo;
pub use source_url::SourceUrl;
use source_url::{Source, checked_url, drive_host};

const MAX_REDIRECTS: usize = 5;
const MAX_METADATA_BYTES: usize = 2 * 1024 * 1024;

/// Outcome of asking a provider to identify the configured credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialProbe {
    /// Accepted by the provider.
    Ok,
    /// Missing or refused by the provider.
    Rejected,
    /// The provider could not answer the request successfully.
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ResolveError {
    #[error("invalid download URL")]
    InvalidUrl,
    #[error("unsupported provider URL")]
    Unsupported,
    #[error("provider credential required")]
    TokenRequired {
        provider: Provider,
        reason: TokenReason,
    },
    #[error("provider denied access")]
    Forbidden,
    #[error("download file was not found")]
    NotFound,
    #[error("provider request failed")]
    Network,
    #[error("provider returned invalid download metadata")]
    InvalidMetadata,
    #[error("download filename is invalid")]
    InvalidName,
    #[error("provider returned an unsafe or unexpected redirect")]
    InvalidRedirect,
}

impl From<ResolveError> for AdapterFailure {
    fn from(error: ResolveError) -> Self {
        match error {
            ResolveError::TokenRequired { reason, .. } => Self::token_required(reason),
            ResolveError::Forbidden => Self::permanent(FailureCode::Forbidden),
            ResolveError::NotFound => Self::permanent(FailureCode::NotFound),
            ResolveError::Network => Self::network(),
            _ => Self::permanent(FailureCode::Unsupported),
        }
    }
}

#[derive(Clone)]
pub struct ModelSources {
    credentials: Arc<Credentials>,
    redactor: Arc<Redactor>,
    client: Client,
    #[cfg(test)]
    fixture_origins: std::collections::HashMap<String, Url>,
}

impl Resolver for ModelSources {
    fn identify(&self, value: &str) -> Result<IdentifiedSource, AdapterFailure> {
        let parsed = SourceUrl::parse(value)?;
        let url = parsed.url.to_string();
        let source = match parsed.provider() {
            Provider::CivitAi => SourceRef::CivitAi(url),
            Provider::HuggingFace => SourceRef::HuggingFace(url),
            Provider::GoogleDrive => SourceRef::GoogleDrive(url),
            Provider::Direct => SourceRef::Direct(url),
        };
        Ok(IdentifiedSource {
            source,
            identity: parsed.identity().clone(),
        })
    }

    fn resolve<'a>(
        &'a self,
        source: &'a IdentifiedSource,
    ) -> PortFuture<'a, Result<ResolvedDownload, AdapterFailure>> {
        Box::pin(async move {
            let parsed = SourceUrl::parse(source.source.url())?;
            Ok(self.resolve_source(&parsed).await?)
        })
    }
}

impl ModelSources {
    /// Tests the saved credential against the provider's identity endpoint.
    pub async fn test_credential(&self, kind: CredentialKind) -> CredentialProbe {
        let Some(token) = self.credentials.token(kind) else {
            return CredentialProbe::Rejected;
        };
        let (host, path) = match kind {
            CredentialKind::Civitai => ("civitai.com", "/api/v1/me"),
            CredentialKind::HuggingFace => ("huggingface.co", "/api/whoami-v2"),
        };
        let url = provider_url(host, path);
        match authorize(self.request(Method::GET, &url), Some(&token))
            .timeout(Duration::from_secs(5))
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => CredentialProbe::Ok,
            Ok(response)
                if matches!(
                    response.status(),
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) =>
            {
                CredentialProbe::Rejected
            }
            _ => CredentialProbe::Network,
        }
    }

    pub fn new(
        credentials: Arc<Credentials>,
        redactor: Arc<Redactor>,
    ) -> Result<Self, ResolveError> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .user_agent("vjump-manager")
            .build()
            .map_err(|_| ResolveError::Network)?;
        Ok(Self {
            credentials,
            redactor,
            client,
            #[cfg(test)]
            fixture_origins: Default::default(),
        })
    }

    async fn resolve_source(&self, source: &SourceUrl) -> Result<ResolvedDownload, ResolveError> {
        if source.persistent_url().is_none() {
            self.redact_transfer_url(&source.url);
        }
        let resolved = match &source.kind {
            Source::Civitai(selection) => self.resolve_civitai(selection).await,
            Source::HuggingFace(repo) => self.resolve_hugging_face(source, repo).await,
            Source::GoogleDrive { id, resource_key } => {
                self.resolve_drive(source, id, resource_key.as_deref())
                    .await
            }
            Source::Direct => self.resolve_direct(source).await,
        }?;
        if self.redactor.redact(resolved.file_name.as_str()) != resolved.file_name.as_str() {
            return Err(ResolveError::InvalidName);
        }
        Ok(resolved)
    }

    async fn resolve_direct(&self, source: &SourceUrl) -> Result<ResolvedDownload, ResolveError> {
        let (url, response) = self
            .follow_unauthenticated(Method::HEAD, source.url.clone(), |_| true)
            .await?;
        let (name, size) = match response.status() {
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => (None, None),
            status_code => {
                check_status(status_code, None)?;
                (
                    disposition_name(response.headers())?,
                    header_size(response.headers(), header::CONTENT_LENGTH),
                )
            }
        };
        let name = name.map_or_else(
            || url_basename(&source.url).or_else(|_| url_basename(&url)),
            Ok,
        )?;
        Ok(ResolvedDownload {
            identity: source.identity().clone(),
            file_name: name,
            expected_hash: None,
            expected_size: size,
            source: TransferSource::Aria2 {
                url: source.url.to_string(),
                hf_bearer: None,
                signed: false,
            },
        })
    }

    async fn resolve_drive(
        &self,
        source: &SourceUrl,
        id: &str,
        resource_key: Option<&str>,
    ) -> Result<ResolvedDownload, ResolveError> {
        let mut probe = provider_url("drive.usercontent.google.com", "/download");
        probe.query_pairs_mut().extend_pairs([
            ("id", id),
            ("export", "download"),
            ("confirm", "t"),
        ]);
        if let Some(key) = resource_key {
            probe.query_pairs_mut().append_pair("resourcekey", key);
            self.redactor.register_secret(key);
        }
        let allowed = |url: &Url| secured(url) && drive_host(url);
        let (_, response) = self
            .follow_unauthenticated(Method::HEAD, probe.clone(), allowed)
            .await?;
        let response = if matches!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
        ) || (response.status().is_success()
            && !response.headers().contains_key(header::CONTENT_DISPOSITION))
        {
            self.follow_unauthenticated(Method::GET, probe, allowed)
                .await?
                .1
        } else {
            response
        };
        check_status(response.status(), None)?;
        let name = disposition_name(response.headers())?.ok_or(ResolveError::InvalidMetadata)?;
        let mut transfer = provider_url("drive.google.com", "/uc");
        transfer.query_pairs_mut().append_pair("id", id);
        if let Some(key) = resource_key {
            transfer.query_pairs_mut().append_pair("resourcekey", key);
        }
        Ok(ResolvedDownload {
            identity: source.identity().clone(),
            file_name: name,
            expected_hash: None,
            expected_size: header_size(response.headers(), header::CONTENT_LENGTH),
            source: TransferSource::GoogleDrive {
                url: transfer.into(),
            },
        })
    }

    async fn follow_unauthenticated(
        &self,
        method: Method,
        mut url: Url,
        allowed: impl Fn(&Url) -> bool,
    ) -> Result<(Url, Response), ResolveError> {
        for hop in 0..=MAX_REDIRECTS {
            let response = self
                .send(
                    self.request(method.clone(), &url)
                        .timeout(Duration::from_secs(15)),
                )
                .await?;
            if !is_redirect(response.status()) {
                return Ok((url, response));
            }
            let target = redirect_target(&url, &response)?;
            if hop == MAX_REDIRECTS || !allowed(&target) {
                return Err(ResolveError::InvalidRedirect);
            }
            if target.query().is_some() {
                self.redact_transfer_url(&target);
            }
            url = target;
        }
        Err(ResolveError::InvalidRedirect)
    }

    fn request(&self, method: Method, url: &Url) -> RequestBuilder {
        #[cfg(test)]
        if let Some(fixture) = url
            .host_str()
            .and_then(|host| self.fixture_origins.get(host))
        {
            let mut target = fixture.clone();
            target.set_path(url.path());
            target.set_query(url.query());
            return self.client.request(method, target);
        }
        self.client
            .request(method, url.clone())
            .header(header::ACCEPT_ENCODING, "identity")
    }

    async fn send(&self, request: RequestBuilder) -> Result<Response, ResolveError> {
        request.send().await.map_err(|_| ResolveError::Network)
    }

    fn redact_transfer_url(&self, url: &Url) {
        self.redactor.register_secret(url.as_str());
        if let Some(query) = url.query() {
            self.redactor.register_secret(query);
        }
    }
}

fn authorize(request: RequestBuilder, token: Option<&Credential>) -> RequestBuilder {
    match token {
        Some(token) => {
            let mut header = header::HeaderValue::from_str(&format!("Bearer {}", token.as_str()))
                .expect("validated bearer token");
            header.set_sensitive(true);
            request.header(header::AUTHORIZATION, header)
        }
        None => request,
    }
}

fn check_status(status: StatusCode, auth: Option<(Provider, bool)>) -> Result<(), ResolveError> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(match auth {
            Some((provider, has_token)) => ResolveError::TokenRequired {
                provider,
                reason: if has_token {
                    TokenReason::Rejected
                } else {
                    TokenReason::Missing
                },
            },
            None => ResolveError::Forbidden,
        }),
        StatusCode::NOT_FOUND | StatusCode::GONE => Err(ResolveError::NotFound),
        StatusCode::PAYMENT_REQUIRED => Err(ResolveError::Forbidden),
        status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
            Err(ResolveError::Network)
        }
        _ => Err(ResolveError::Unsupported),
    }
}

fn is_redirect(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

fn redirect_target(url: &Url, response: &Response) -> Result<Url, ResolveError> {
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .filter(|value| {
            !value.is_empty()
                && !value.contains('\\')
                && !value.chars().any(|c| c.is_control() || c.is_whitespace())
                && !value
                    .strip_prefix("//")
                    .or_else(|| value.split_once("://").map(|(_, authority)| authority))
                    .is_some_and(|authority| {
                        authority
                            .split(['/', '?', '#'])
                            .next()
                            .is_some_and(|text| text.contains('@'))
                    })
        })
        .ok_or(ResolveError::InvalidRedirect)?;
    let joined = url
        .join(location)
        .map_err(|_| ResolveError::InvalidRedirect)?;
    checked_url(joined.as_str(), 16 * 1024).map_err(|_| ResolveError::InvalidRedirect)
}

fn secured(url: &Url) -> bool {
    url.scheme() == "https" && url.port_or_known_default() == Some(443)
}

fn provider_url(host: &str, path: &str) -> Url {
    let mut url = Url::parse(&format!("https://{host}")).expect("provider host");
    url.set_path(path);
    url
}

fn header_size(headers: &header::HeaderMap, name: impl header::AsHeaderName) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

fn url_basename(url: &Url) -> Result<SafeName, ResolveError> {
    let basename = url
        .path_segments()
        .and_then(Iterator::last)
        .ok_or(ResolveError::InvalidName)?;
    let decoded = percent_decode_str(basename)
        .decode_utf8()
        .map_err(|_| ResolveError::InvalidName)?;
    SafeName::new(decoded.as_ref()).map_err(|_| ResolveError::InvalidName)
}

fn disposition_name(headers: &header::HeaderMap) -> Result<Option<SafeName>, ResolveError> {
    let Some(value) = headers
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
    else {
        return Ok(None);
    };
    let mut filename = None;
    let mut quoted = false;
    let mut escaped = false;
    let parts = value.split(|character| {
        if escaped {
            escaped = false;
        } else if quoted && character == '\\' {
            escaped = true;
        } else if character == '"' {
            quoted = !quoted;
        } else if character == ';' && !quoted {
            return true;
        }
        false
    });
    for part in parts.skip(1) {
        let Some((key, raw)) = part.trim().split_once('=') else {
            continue;
        };
        let value = raw.trim();
        if key.trim().eq_ignore_ascii_case("filename*") {
            let mut fields = value.splitn(3, '\'');
            if fields
                .next()
                .is_some_and(|charset| charset.eq_ignore_ascii_case("utf-8"))
                && let Some(encoded) = fields.nth(1)
                && let Ok(name) = percent_decode_str(encoded).decode_utf8()
            {
                return SafeName::new(name.as_ref())
                    .map(Some)
                    .map_err(|_| ResolveError::InvalidName);
            }
        } else if key.trim().eq_ignore_ascii_case("filename") && filename.is_none() {
            filename = Some(
                value
                    .strip_prefix('"')
                    .and_then(|part| part.strip_suffix('"'))
                    .unwrap_or(value),
            );
        }
    }
    filename
        .map(|name| SafeName::new(name).map_err(|_| ResolveError::InvalidName))
        .transpose()
}

async fn metadata_json<T: DeserializeOwned>(mut response: Response) -> Result<T, ResolveError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ResolveError::Network)? {
        if body.len() + chunk.len() > MAX_METADATA_BYTES {
            return Err(ResolveError::InvalidMetadata);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| ResolveError::InvalidMetadata)
}
