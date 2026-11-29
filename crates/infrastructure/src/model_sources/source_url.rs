use std::fmt;

use domain::acquisition::{Provider, ProviderIdentity};
use reqwest::Url;
use sha2::{Digest, Sha256};

use super::{HuggingFaceRepo, ResolveError, civitai::CivitaiSelection, provider_url};

pub(super) fn civitai_file_identity(version: u64, file: u64) -> ProviderIdentity {
    ProviderIdentity::new(Provider::CivitAi, format!("{version}:{file}"))
}

pub(super) fn hashed_identity(provider: Provider, canonical: &str) -> ProviderIdentity {
    ProviderIdentity::new(
        provider,
        format!("{:x}", Sha256::digest(canonical.as_bytes())),
    )
}

pub(super) enum Source {
    Civitai(CivitaiSelection),
    HuggingFace(HuggingFaceRepo),
    GoogleDrive {
        id: String,
        resource_key: Option<String>,
    },
    Direct,
}

/// Parsed source URL. Only the public URL may be used in queue history and UI events.
pub struct SourceUrl {
    pub(super) url: Url,
    pub(super) kind: Source,
    identity: ProviderIdentity,
    public_url: String,
    replayable: bool,
}

impl fmt::Debug for SourceUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SourceUrl")
            .field("provider", &self.provider())
            .finish_non_exhaustive()
    }
}

impl SourceUrl {
    pub fn parse(value: &str) -> Result<Self, ResolveError> {
        let url = checked_url(value, 2048)?;
        let (kind, identity, public_url, replayable) = if civitai_host(&url) {
            let selection = CivitaiSelection::parse(&url)?;
            let public = selection.public_url();
            let identity = selection.identity();
            (Source::Civitai(selection), identity, public, true)
        } else if hf_host(&url) {
            let repo = HuggingFaceRepo::parse(&url, value)?;
            let public = repo.url().to_string();
            let identity = hashed_identity(Provider::HuggingFace, &public);
            (Source::HuggingFace(repo), identity, public, true)
        } else if drive_host(&url) {
            let (id, resource_key) = parse_drive(&url)?;
            let public =
                provider_url("drive.google.com", &format!("/file/d/{id}/view")).to_string();
            let identity = ProviderIdentity::new(Provider::GoogleDrive, id.clone());
            let replayable = resource_key.is_none();
            (
                Source::GoogleDrive { id, resource_key },
                identity,
                public,
                replayable,
            )
        } else {
            let identity = hashed_identity(Provider::Direct, url.as_str());
            let mut public = url.clone();
            public.set_query(None);
            (
                Source::Direct,
                identity,
                public.to_string(),
                url.query().is_none(),
            )
        };
        Ok(Self {
            url,
            kind,
            identity,
            public_url,
            replayable,
        })
    }

    pub fn provider(&self) -> Provider {
        match &self.kind {
            Source::Civitai(_) => Provider::CivitAi,
            Source::HuggingFace(_) => Provider::HuggingFace,
            Source::GoogleDrive { .. } => Provider::GoogleDrive,
            Source::Direct => Provider::Direct,
        }
    }

    /// CivitAI model and selector URLs become a version/file identity after metadata resolution.
    pub fn identity(&self) -> &ProviderIdentity {
        &self.identity
    }

    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    /// Returns the public URL if it is also sufficient to reconstruct the request after restart.
    pub fn persistent_url(&self) -> Option<&str> {
        self.replayable.then_some(self.public_url())
    }
}

pub(super) fn checked_url(value: &str, max_length: usize) -> Result<Url, ResolveError> {
    if value.chars().count() > max_length
        || value.contains('\\')
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ResolveError::InvalidUrl);
    }
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
        .filter(|authority| !authority.is_empty() && !authority.contains('@'));
    let mut url = Url::parse(value).map_err(|_| ResolveError::InvalidUrl)?;
    if authority.is_none()
        || !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ResolveError::InvalidUrl);
    }
    url.set_fragment(None);
    Ok(url)
}

pub(super) fn civitai_host(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("civitai.com" | "civitai.green" | "civitai.red")
    )
}

pub(super) fn hf_host(url: &Url) -> bool {
    matches!(url.host_str(), Some("huggingface.co" | "hf.co"))
}

pub(super) fn drive_host(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("drive.google.com" | "drive.usercontent.google.com")
    ) || (url.host_str() == Some("docs.google.com") && url.path() == "/uc")
}

fn parse_drive(url: &Url) -> Result<(String, Option<String>), ResolveError> {
    let path = url.path().trim_end_matches('/');
    let path_parts: Vec<_> = path.split('/').collect();
    let id = match path_parts.as_slice() {
        ["", "file", "d", id] | ["", "file", "d", id, "view" | "preview" | "edit"]
            if url.host_str() == Some("drive.google.com") =>
        {
            Some((*id).into())
        }
        ["", "open" | "uc" | "download"] => query_value(url, "id"),
        _ => return Err(ResolveError::Unsupported),
    };
    let valid = |value: &str| {
        !value.is_empty()
            && value.len() <= 256
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    };
    let id = id.filter(|id| valid(id)).ok_or(ResolveError::InvalidUrl)?;
    let resource_key = query_value(url, "resourcekey");
    if resource_key.as_deref().is_some_and(|key| !valid(key)) {
        return Err(ResolveError::InvalidUrl);
    }
    Ok((id, resource_key))
}

pub(super) fn query_value(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.into_owned())
}
