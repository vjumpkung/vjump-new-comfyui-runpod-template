use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{
    ModelSources, Provider, ResolveError, ResolvedDownload, TokenReason, TransferSource, authorize,
    check_status, is_redirect, metadata_json, provider_url, redirect_target, secured,
    source_url::{civitai_file_identity, civitai_host, hashed_identity, query_value},
};
use crate::credentials::{Credential, CredentialKind};
use domain::{
    acquisition::{ExpectedHash, ProviderIdentity},
    shared::SafeName,
};
use percent_encoding::percent_decode_str;
use reqwest::{Method, Url};

#[derive(Clone, Copy)]
enum ModelOrVersion {
    Model(u64),
    Version(u64),
}

pub(super) struct CivitaiSelection {
    host: String,
    target: ModelOrVersion,
    file_id: Option<u64>,
    filters: [Option<String>; 4],
}

const FILTER_NAMES: [&str; 4] = ["type", "format", "size", "fp"];

impl CivitaiSelection {
    pub(super) fn parse(url: &Url) -> Result<Self, ResolveError> {
        let mut path: Vec<_> = url.path().trim_matches('/').split('/').collect();
        if matches!(path.as_slice(), ["models", _, _]) {
            path.pop();
        }
        let target = match path.as_slice() {
            ["models", model] => {
                let model = positive_id(model)?;
                query_value(url, "modelVersionId")
                    .as_deref()
                    .map(positive_id)
                    .transpose()?
                    .map_or(ModelOrVersion::Model(model), ModelOrVersion::Version)
            }
            ["api", "download", "models", version]
            | ["api", "v1", "model-versions", version]
            | ["model-versions", version] => ModelOrVersion::Version(positive_id(version)?),
            _ => return Err(ResolveError::Unsupported),
        };
        let file_id = query_value(url, "fileId")
            .as_deref()
            .map(positive_id)
            .transpose()?;
        let filters = FILTER_NAMES.map(|key| query_value(url, key));
        if filters.iter().flatten().any(|value| {
            value.is_empty()
                || value.len() > 64
                || !value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'_' | b'-' | b'.')
                })
        }) {
            return Err(ResolveError::InvalidUrl);
        }
        Ok(Self {
            host: url.host_str().expect("validated provider host").to_owned(),
            target,
            file_id,
            filters,
        })
    }

    pub(super) fn public_url(&self) -> String {
        self.selection_url(&self.host).to_string()
    }

    pub(super) fn identity(&self) -> ProviderIdentity {
        if let (ModelOrVersion::Version(version), Some(file)) = (self.target, self.file_id) {
            return civitai_file_identity(version, file);
        }
        hashed_identity(
            Provider::CivitAi,
            self.selection_url("civitai.com").as_str(),
        )
    }

    fn selection_url(&self, host: &str) -> Url {
        let path = match self.target {
            ModelOrVersion::Model(id) => format!("/models/{id}"),
            ModelOrVersion::Version(id) => format!("/api/download/models/{id}"),
        };
        let mut url = provider_url(host, &path);
        if let Some(file) = self.file_id {
            url.query_pairs_mut()
                .append_pair("fileId", &file.to_string());
        } else {
            for (key, value) in FILTER_NAMES.into_iter().zip(&self.filters) {
                if let Some(value) = value {
                    url.query_pairs_mut()
                        .append_pair(key, &value.to_ascii_lowercase());
                }
            }
        }
        url
    }
}

fn positive_id(value: &str) -> Result<u64, ResolveError> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or(ResolveError::InvalidUrl)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    model_versions: Vec<VersionRef>,
}

#[derive(Deserialize)]
struct VersionRef {
    id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    #[serde(flatten)]
    access: Access,
    files: Vec<File>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Access {
    early_access_ends_at: Option<String>,
    availability: Option<String>,
    paid_access: Option<Value>,
    licensing_fee: Option<f64>,
}

impl Access {
    fn restricted(&self) -> bool {
        self.early_access_ends_at.as_deref().is_some_and(|end| {
            OffsetDateTime::parse(end, &Rfc3339)
                .map_or(true, |date| date > OffsetDateTime::from(SystemTime::now()))
        }) || self.availability.as_deref().is_some_and(|availability| {
            availability.eq_ignore_ascii_case("earlyaccess")
                || availability.eq_ignore_ascii_case("paid")
        }) || matches!(
            &self.paid_access,
            Some(Value::Bool(true) | Value::Object(_))
        ) || self.licensing_fee.is_some_and(|fee| fee > 0.0)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    id: u64,
    name: String,
    #[serde(default)]
    primary: bool,
    #[serde(rename = "type")]
    file_type: Option<String>,
    metadata: Option<FileMetadata>,
    #[serde(rename = "sizeKB")]
    size_kb: Option<f64>,
    size_bytes: Option<u64>,
    hashes: Option<FileHashes>,
}

#[derive(Default, Deserialize)]
struct FileMetadata {
    format: Option<String>,
    size: Option<String>,
    fp: Option<String>,
}

#[derive(Deserialize)]
struct FileHashes {
    #[serde(rename = "SHA256", alias = "sha256")]
    sha256: Option<String>,
}

impl File {
    fn matches(&self, selection: &CivitaiSelection) -> bool {
        if let Some(id) = selection.file_id {
            return id == self.id;
        }
        let meta = self.metadata.as_ref();
        let actual = [
            self.file_type.as_deref(),
            meta.and_then(|meta| meta.format.as_deref()),
            meta.and_then(|meta| meta.size.as_deref()),
            meta.and_then(|meta| meta.fp.as_deref()),
        ];
        selection
            .filters
            .iter()
            .zip(actual)
            .all(|(wanted, actual)| {
                wanted.as_ref().is_none_or(|wanted| {
                    actual.is_some_and(|actual| actual.eq_ignore_ascii_case(wanted))
                })
            })
    }

    fn size(&self) -> Option<u64> {
        self.size_bytes
            .or_else(|| {
                self.size_kb
                    .map(|size| (size * 1024.0).round())
                    .filter(|size| (1.0..u64::MAX as f64).contains(size))
                    .map(|size| size as u64)
            })
            .filter(|size| *size > 0)
    }
}

impl ModelSources {
    pub(super) async fn resolve_civitai(
        &self,
        selection: &CivitaiSelection,
    ) -> Result<ResolvedDownload, ResolveError> {
        let token =
            self.credentials
                .token(CredentialKind::Civitai)
                .ok_or(ResolveError::TokenRequired {
                    provider: Provider::CivitAi,
                    reason: TokenReason::Missing,
                })?;
        let version_id = match selection.target {
            ModelOrVersion::Version(id) => id,
            ModelOrVersion::Model(id) => {
                let url = provider_url(&selection.host, &format!("/api/v1/models/{id}"));
                let model: Model = self.civitai_json(&url, &token).await?;
                model
                    .model_versions
                    .first()
                    .map(|version| version.id)
                    .filter(|id| *id > 0)
                    .ok_or(ResolveError::NotFound)?
            }
        };
        let url = provider_url(
            &selection.host,
            &format!("/api/v1/model-versions/{version_id}"),
        );
        let version: Version = self.civitai_json(&url, &token).await?;
        if version.access.restricted() {
            return Err(ResolveError::Forbidden);
        }
        let mut candidates = version.files.iter().filter(|file| file.matches(selection));
        let first = candidates.next().ok_or(ResolveError::NotFound)?;
        let file = if first.primary {
            first
        } else {
            candidates.find(|file| file.primary).unwrap_or(first)
        };
        if file.id == 0 {
            return Err(ResolveError::InvalidMetadata);
        }
        let name = SafeName::new(file.name.as_str()).map_err(|_| ResolveError::InvalidName)?;
        let sha256 = file
            .hashes
            .as_ref()
            .and_then(|hashes| hashes.sha256.as_deref())
            .and_then(|hash| ExpectedHash::new(hash).ok())
            .ok_or(ResolveError::InvalidMetadata)?;
        let size = file.size().ok_or(ResolveError::InvalidMetadata)?;
        let mut download = provider_url(
            &selection.host,
            &format!("/api/download/models/{version_id}"),
        );
        download
            .query_pairs_mut()
            .append_pair("fileId", &file.id.to_string());
        let response = self
            .send(
                authorize(self.request(Method::GET, &download), Some(&token))
                    .timeout(Duration::from_secs(15)),
            )
            .await?;
        if !is_redirect(response.status()) {
            check_status(response.status(), Some((Provider::CivitAi, true)))?;
            return Err(ResolveError::InvalidRedirect);
        }
        let signed = redirect_target(&download, &response)?;
        if !secured(&signed) || civitai_host(&signed) || contains_credential(&signed, &token) {
            return Err(ResolveError::InvalidRedirect);
        }
        self.redact_transfer_url(&signed);
        Ok(ResolvedDownload {
            identity: civitai_file_identity(version_id, file.id),
            file_name: name,
            expected_hash: Some(sha256),
            expected_size: Some(size),
            source: TransferSource::Aria2 {
                url: signed.into(),
                hf_bearer: None,
                signed: true,
            },
        })
    }

    async fn civitai_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &Url,
        token: &Credential,
    ) -> Result<T, ResolveError> {
        let response = self
            .send(
                authorize(self.request(Method::GET, url), Some(token))
                    .timeout(Duration::from_secs(15)),
            )
            .await?;
        check_status(response.status(), Some((Provider::CivitAi, true)))?;
        metadata_json(response).await
    }
}

pub(super) fn contains_credential(url: &Url, token: &Credential) -> bool {
    let value = token.as_str();
    url.as_str().contains(value)
        || percent_decode_str(url.as_str())
            .decode_utf8_lossy()
            .contains(value)
        || url
            .query_pairs()
            .any(|(key, part)| key.contains(value) || part.contains(value))
}
