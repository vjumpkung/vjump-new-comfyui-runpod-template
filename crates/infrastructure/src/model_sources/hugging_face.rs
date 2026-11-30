use std::{path::Path, time::Duration};

use domain::{acquisition::ExpectedHash, shared::SafeName};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use reqwest::{Method, Response, Url, header};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{
    ModelSources, Provider, ResolveError, ResolvedDownload, SourceUrl, TransferSource, authorize,
    check_status, civitai::contains_credential, header_size, is_redirect, metadata_json,
    provider_url, redirect_target, secured, source_url::hf_host,
};
use crate::credentials::{Credential, CredentialKind};

const HF_HOST: &str = "huggingface.co";
const HF_REDIRECTS: usize = 3;
/// huggingface_hub `MAX_HTTP_DOWNLOAD_SIZE`: hf refuses larger files over plain HTTP when Xet is disabled.
const HF_HTTP_MAX_SIZE: u64 = 50_000_000_000;

#[derive(Clone, PartialEq, Eq)]
pub struct HuggingFaceRepo {
    repo: String,
    revision: String,
    path: String,
    repo_type: Option<&'static str>,
}

impl HuggingFaceRepo {
    pub(super) fn parse(url: &Url, original: &str) -> Result<Self, ResolveError> {
        // Check before Url's WHATWG dot-segment normalization erases evidence of traversal.
        let raw = original
            .split_once("://")
            .ok_or(ResolveError::InvalidUrl)?
            .1;
        let authority_and_path = raw.split(['?', '#']).next().unwrap_or_default();
        for raw_segment in authority_and_path.split('/').skip(1) {
            let segment = decoded(raw_segment)?;
            if segment.split('/').any(|part| matches!(part, "." | "..")) || segment.contains('\\') {
                return Err(ResolveError::InvalidUrl);
            }
        }

        let segments: Vec<_> = url
            .path_segments()
            .ok_or(ResolveError::InvalidUrl)?
            .map(decoded)
            .collect::<Result<_, _>>()?;
        let (repo_type, parts) = match segments.first().map(String::as_str) {
            Some("datasets") => (Some("dataset"), &segments[1..]),
            Some("spaces") => (Some("space"), &segments[1..]),
            _ => (None, segments.as_slice()),
        };
        let [owner, repo, marker, revision, path @ ..] = parts else {
            return Err(ResolveError::Unsupported);
        };
        if !matches!(marker.as_str(), "resolve" | "blob") || path.is_empty() {
            return Err(ResolveError::Unsupported);
        }
        if !valid_repo_segment(owner)
            || !valid_repo_segment(repo)
            || revision.split('/').any(str::is_empty)
            || path[0].starts_with('-')
            || path
                .iter()
                .any(|part| part.contains(['/', ':']) || matches!(part.as_str(), "~"))
        {
            return Err(ResolveError::InvalidUrl);
        }
        for part in path {
            SafeName::new(part.as_str()).map_err(|_| ResolveError::InvalidName)?;
        }
        let repo = Self {
            repo: format!("{owner}/{repo}"),
            revision: revision.clone(),
            path: path.join("/"),
            repo_type,
        };
        repo.name()?;
        Ok(repo)
    }

    pub(super) fn url(&self) -> Url {
        let mut url = provider_url(HF_HOST, "/");
        let mut segments = url
            .path_segments_mut()
            .expect("provider URL is hierarchical");
        match self.repo_type {
            Some("dataset") => {
                segments.push("datasets");
            }
            Some("space") => {
                segments.push("spaces");
            }
            _ => {}
        }
        segments
            .extend(self.repo.split('/'))
            .push("resolve")
            .push(&self.revision)
            .extend(self.path.split('/'));
        drop(segments);
        url
    }

    fn paths_info_url(&self) -> Url {
        let mut url = provider_url(HF_HOST, "/api");
        url.path_segments_mut()
            .expect("provider URL is hierarchical")
            .push(&format!("{}s", self.repo_type.unwrap_or("model")))
            .extend(self.repo.split('/'))
            .push("paths-info")
            .push(&self.revision);
        url
    }

    fn name(&self) -> Result<SafeName, ResolveError> {
        let basename = self
            .path
            .rsplit('/')
            .next()
            .ok_or(ResolveError::InvalidName)?;
        if !basename.starts_with("diffusion_pytorch_model") {
            return SafeName::new(basename).map_err(|_| ResolveError::InvalidName);
        }
        let path = Path::new(basename);
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .ok_or(ResolveError::InvalidName)?;
        let digest = format!("{:x}", Sha256::digest(self.repo.as_bytes()));
        let mut name = format!("{stem}-{}", &digest[..8]);
        if let Some(ext) = path.extension().and_then(|value| value.to_str()) {
            name.push('.');
            name.push_str(ext);
        }
        SafeName::new(name).map_err(|_| ResolveError::InvalidName)
    }
}

fn decoded(segment: &str) -> Result<String, ResolveError> {
    let decoded = percent_decode_str(segment)
        .decode_utf8()
        .map_err(|_| ResolveError::InvalidUrl)?;
    if decoded.chars().any(char::is_control) {
        return Err(ResolveError::InvalidUrl);
    }
    Ok(decoded.into_owned())
}

fn valid_repo_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with(['-', '.'])
        && !segment.ends_with(['-', '.'])
        && !segment.contains("--")
        && !segment.contains("..")
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

#[derive(Default, Deserialize)]
struct PathInfo {
    path: String,
    size: Option<u64>,
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    sha256: Option<String>,
    oid: Option<String>,
    size: Option<u64>,
}

impl ModelSources {
    pub(super) async fn resolve_hugging_face(
        &self,
        source: &SourceUrl,
        repo: &HuggingFaceRepo,
    ) -> Result<ResolvedDownload, ResolveError> {
        let token = self.credentials.token(CredentialKind::HuggingFace);
        let response = self.hf_head(repo, token.as_ref()).await?;
        let external = is_redirect(response.status());
        let headers = response.headers();
        let mut size = header_size(headers, "x-linked-size").or_else(|| {
            if external {
                None
            } else {
                header_size(headers, header::CONTENT_LENGTH)
            }
        });
        let mut sha256 = headers
            .get("x-linked-etag")
            .and_then(|etag| etag.to_str().ok())
            .and_then(|etag| {
                ExpectedHash::new(etag.trim().trim_start_matches("W/").trim_matches('"')).ok()
            });
        if sha256.is_none()
            && let Some(info) = self.hf_path_info(repo, token.as_ref()).await
        {
            let PathInfo {
                size: api_size,
                lfs,
                ..
            } = info;
            if let Some(lfs) = lfs {
                sha256 = lfs
                    .sha256
                    .or(lfs.oid)
                    .and_then(|hash| ExpectedHash::new(hash).ok());
                size = size.or(lfs.size);
            }
            size = size.or(api_size);
        }
        let transfer = if size.is_some_and(|size| size > HF_HTTP_MAX_SIZE) {
            TransferSource::Aria2 {
                url: repo.url().into(),
                hf_bearer: token.map(|token| token.as_str().to_owned()),
                signed: false,
            }
        } else {
            TransferSource::HuggingFace {
                repo: repo.repo.clone(),
                revision: repo.revision.clone(),
                path: repo.path.clone(),
                repo_type: repo.repo_type.map(str::to_owned),
                url: repo.url().into(),
                token: token.map(|token| token.as_str().to_owned()),
            }
        };
        Ok(ResolvedDownload {
            identity: source.identity().clone(),
            file_name: repo.name()?,
            expected_hash: sha256,
            expected_size: size,
            source: transfer,
        })
    }

    async fn hf_path_info(
        &self,
        repo: &HuggingFaceRepo,
        token: Option<&Credential>,
    ) -> Option<PathInfo> {
        let url = repo.paths_info_url();
        let body = format!(
            "paths={}",
            utf8_percent_encode(&repo.path, NON_ALPHANUMERIC)
        );
        let request = self
            .request(Method::POST, &url)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .timeout(Duration::from_secs(15));
        let response = self.send(authorize(request, token)).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let entries: Vec<PathInfo> = metadata_json(response).await.ok()?;
        entries.into_iter().find(|info| info.path == repo.path)
    }

    async fn hf_head(
        &self,
        repo: &HuggingFaceRepo,
        mut token: Option<&Credential>,
    ) -> Result<Response, ResolveError> {
        let configured_token = token;
        let mut url = repo.url();
        for hop in 0..=HF_REDIRECTS {
            let request = self
                .request(Method::HEAD, &url)
                .timeout(Duration::from_secs(15));
            let response = self.send(authorize(request, token)).await?;
            if !is_redirect(response.status()) {
                check_status(
                    response.status(),
                    Some((Provider::HuggingFace, configured_token.is_some())),
                )?;
                return Ok(response);
            }
            let target = redirect_target(&url, &response)?;
            if !secured(&target)
                || configured_token.is_some_and(|token| contains_credential(&target, token))
            {
                return Err(ResolveError::InvalidRedirect);
            }
            if target.query().is_some() {
                self.redact_transfer_url(&target);
            }
            if !hf_host(&target) {
                // The Hub attaches file metadata to the CDN redirect. HEAD must stop here.
                self.redact_transfer_url(&target);
                return Ok(response);
            }
            if hop == HF_REDIRECTS {
                return Err(ResolveError::InvalidRedirect);
            }
            if target.origin() != url.origin() {
                token = None;
            }
            url = target;
        }
        Err(ResolveError::InvalidRedirect)
    }
}
