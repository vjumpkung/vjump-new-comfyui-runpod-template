//! The model-pack index, pack previews, and resource-list imports (FR-BE-CAT-1–8).

mod cache;
mod parse;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use percent_encoding::percent_decode_str;
use reqwest::{
    Client, Response, StatusCode, Url,
    header::{ETAG, IF_NONE_MATCH},
    redirect::Policy,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::{model_sources::SourceUrl, shared::redact::Redactor};

use self::{cache::Cache, parse::Index};

pub use parse::parse_resource_list;

const INDEX_LIMIT: usize = 1024 * 1024;
const LIST_LIMIT: usize = 2 * 1024 * 1024;
const LIST_TTL: Duration = Duration::from_secs(600);
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REDIRECTS: usize = 5;
const BUNDLED: &str = include_str!("../../../resources/comfy_model_packs.json");
static BUNDLED_INDEX: LazyLock<Index> =
    LazyLock::new(|| parse::index(BUNDLED.as_bytes()).unwrap_or_default());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogSource {
    Remote,
    Cache,
    Bundled,
}

#[derive(Clone)]
pub struct CatalogSnapshot {
    pub source: CatalogSource,
    pub fetched_at_ms: Option<u64>,
    pub error: Option<String>,
    pub warnings: u32,
    pub categories: Vec<PackCategory>,
}

#[derive(Clone)]
pub struct PackCategory {
    pub name: String,
    pub packs: Vec<Pack>,
}

#[derive(Clone)]
pub struct Pack {
    pub id: String,
    pub name: String,
    pub url: String,
}

pub struct PackPreview {
    pub pack: Pack,
    pub items: Vec<ResourceItem>,
    pub invalid: Vec<InvalidItem>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ResourceList {
    pub items: Vec<ResourceItem>,
    pub invalid: Vec<InvalidItem>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ResourceItem {
    pub name: String,
    pub url: String,
    #[serde(rename = "type")]
    pub category: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct InvalidItem {
    pub index: usize,
    pub reason: String,
}

/// Fetch and validation errors contain no request URLs, body text or headers.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("the resource URL is invalid")]
    InvalidUrl,
    #[error("the catalog source could not be reached")]
    Unavailable,
    #[error("the catalog source returned HTTP {0}")]
    HttpStatus(u16),
    #[error("the catalog document exceeds its size limit")]
    TooLarge,
    #[error("the catalog document is not valid JSON in the expected format")]
    InvalidJson,
    #[error("the resource list exceeds 2,000 entries")]
    TooManyItems,
    #[error("the model pack does not exist")]
    PackNotFound,
}

/// Uses a dedicated unauthenticated HTTP client and one last-good index.
pub struct Catalog {
    source: Option<IndexSource>,
    client: Option<Client>,
    ttl: Duration,
    cache: Cache,
    state: Mutex<State>,
}

enum IndexSource {
    Http(Url),
    File(PathBuf),
}

#[derive(Default)]
struct State {
    last_attempt: Option<Instant>,
    error: Option<String>,
    good: Option<LastGood>,
}

struct LastGood {
    source: CatalogSource,
    index: Index,
    fetched_at_ms: Option<u64>,
    etag: Option<String>,
}

impl Catalog {
    pub fn new(source_url: &str, ttl: Duration, state_dir: &Path, redactor: Arc<Redactor>) -> Self {
        let source = index_source(source_url);
        let client = Client::builder()
            .timeout(TIMEOUT)
            .referer(false)
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() > MAX_REDIRECTS
                    || http_url(attempt.url().as_str()).is_none()
                {
                    attempt.error("invalid catalog redirect")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .ok();
        Self {
            source,
            client,
            ttl,
            cache: Cache::new(state_dir, source_url, redactor),
            state: Mutex::default(),
        }
    }

    /// Loads on first use and revalidates when the refresh TTL expires.
    pub async fn get(&self) -> CatalogSnapshot {
        self.read(false).await
    }

    /// Revalidates even when the current index is fresh.
    pub async fn refresh(&self) -> CatalogSnapshot {
        self.read(true).await
    }

    async fn read(&self, force: bool) -> CatalogSnapshot {
        let mut state = self.state.lock().await;
        if state.last_attempt.is_none() {
            state.good = self.cache.load_index().await;
        }
        if force
            || state
                .last_attempt
                .is_none_or(|time| time.elapsed() >= self.ttl)
        {
            match self.fetch_index(state.good.as_ref()).await {
                Ok(good) => {
                    self.cache.save_index(&good).await;
                    state.good = Some(good);
                    state.error = None;
                }
                Err(error) => {
                    if let Some(good) = &mut state.good {
                        good.source = CatalogSource::Cache;
                    }
                    state.error = Some(error.to_string());
                }
            }
            state.last_attempt = Some(Instant::now());
        }
        let (source, fetched_at_ms, index) = match &state.good {
            Some(good) => (good.source, good.fetched_at_ms, &good.index),
            None => (CatalogSource::Bundled, None, &*BUNDLED_INDEX),
        };
        CatalogSnapshot {
            source,
            fetched_at_ms,
            error: state.error.clone(),
            warnings: index.warnings,
            categories: index.categories.clone(),
        }
    }

    async fn fetch_index(&self, previous: Option<&LastGood>) -> Result<LastGood, CatalogError> {
        let previous_etag = previous.and_then(|good| good.etag.as_deref());
        let (index, etag) = match self.source.as_ref().ok_or(CatalogError::InvalidUrl)? {
            IndexSource::Http(url) => {
                let response = self.request(url.clone(), previous_etag).await?;
                if response.status() == StatusCode::NOT_MODIFIED {
                    let previous = previous
                        .filter(|good| good.etag.is_some())
                        .ok_or(CatalogError::HttpStatus(304))?;
                    (
                        previous.index.clone(),
                        response_etag(&response).or_else(|| previous.etag.clone()),
                    )
                } else {
                    let etag = response_etag(&response);
                    let input = response_bytes(response, INDEX_LIMIT).await?;
                    (blocking(move || parse::index(&input)).await?, etag)
                }
            }
            IndexSource::File(path) => {
                let path = path.clone();
                let index = tokio::time::timeout(
                    TIMEOUT,
                    blocking(move || parse::index(&cache::read_bounded(&path, INDEX_LIMIT)?)),
                )
                .await
                .map_err(|_| CatalogError::Unavailable)??;
                (index, None)
            }
        };
        Ok(LastGood {
            source: CatalogSource::Remote,
            index,
            etag,
            fetched_at_ms: Some(now_ms()),
        })
    }

    /// Looks up a pack in the active index and fetches its preview by URL.
    pub async fn preview(&self, id: &str) -> Result<PackPreview, CatalogError> {
        let pack = self
            .get()
            .await
            .categories
            .into_iter()
            .flat_map(|category| category.packs)
            .find(|pack| pack.id == id)
            .ok_or(CatalogError::PackNotFound)?;
        let ResourceList { items, invalid } = self.fetch_resource_list(&pack.url).await?;
        Ok(PackPreview {
            pack,
            items,
            invalid,
        })
    }

    /// Fetches a resource list for a preview, pack download, or URL import.
    pub async fn fetch_resource_list(&self, url: &str) -> Result<ResourceList, CatalogError> {
        let parsed_url = http_url(url).ok_or(CatalogError::InvalidUrl)?;
        let id = digest(url.as_bytes());
        if let Some(list) = self.cache.load_list(&id).await {
            return Ok(list);
        }
        let response = self.request(parsed_url, None).await?;
        let input = response_bytes(response, LIST_LIMIT).await?;
        let list = blocking(move || parse_resource_list(&input)).await?;
        self.cache.save_list(&id, &list).await;
        Ok(list)
    }

    async fn request(&self, url: Url, etag: Option<&str>) -> Result<Response, CatalogError> {
        let client = self.client.as_ref().ok_or(CatalogError::Unavailable)?;
        let mut request = client.get(url);
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        request.send().await.map_err(|_| CatalogError::Unavailable)
    }
}

fn response_etag(response: &Response) -> Option<String> {
    Some(response.headers().get(ETAG)?.to_str().ok()?.to_owned())
}

async fn response_bytes(mut response: Response, limit: usize) -> Result<Vec<u8>, CatalogError> {
    if !response.status().is_success() {
        return Err(CatalogError::HttpStatus(response.status().as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(CatalogError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| CatalogError::Unavailable)?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(CatalogError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn index_source(text: &str) -> Option<IndexSource> {
    if let Some(url) = http_url(text) {
        return Some(IndexSource::Http(url));
    }
    // URL parsing normalizes file:relative into file:///relative.
    if !text.starts_with("file://") {
        return None;
    }
    let url = Url::parse(text).ok()?;
    if url.query().is_some() || url.fragment().is_some() || url.host().is_some() {
        return None;
    }
    let path = url.to_file_path().ok()?;
    path.is_absolute().then_some(IndexSource::File(path))
}

fn http_url(text: &str) -> Option<Url> {
    if text.len() > 2048
        || text.trim() != text
        || text.contains('\\')
        || text.chars().any(char::is_control)
    {
        return None;
    }
    let (_, rest) = text.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then_some(url)
}

/// Presents a canonical resource URL with only the provider's public selectors.
pub fn public_url(redactor: &Redactor, url: &str) -> String {
    if let Ok(source) = SourceUrl::parse(url) {
        let public = source.public_url();
        if !safe_url_text(redactor, public) {
            return hidden_url(url);
        }
        return if source.persistent_url().is_none() {
            // Different private URLs can share one public path. Preserve distinct selections.
            format!("{public}#redacted-{}", url_id(url))
        } else {
            public.to_owned()
        };
    }
    plain_public_url(redactor, url)
}

fn plain_public_url(redactor: &Redactor, url: &str) -> String {
    if exact_url_is_persistable(redactor, url) {
        return url.to_owned();
    }
    if let Some(mut parsed) = http_url(url) {
        parsed.set_query(None);
        parsed.set_fragment(None);
        if safe_url_text(redactor, parsed.as_str()) {
            parsed.set_fragment(Some(&format!("redacted-{}", url_id(url))));
            return parsed.into();
        }
    }
    hidden_url(url)
}

fn exact_url_is_persistable(redactor: &Redactor, url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| url.query().is_none() && url.fragment().is_none())
        && safe_url_text(redactor, url)
}

fn persisted_resource_url(redactor: &Redactor, url: &str) -> Option<String> {
    if let Ok(source) = SourceUrl::parse(url) {
        let public = source.persistent_url()?;
        safe_url_text(redactor, public).then(|| public.to_owned())
    } else {
        exact_url_is_persistable(redactor, url).then(|| url.to_owned())
    }
}

fn safe_url_text(redactor: &Redactor, url: &str) -> bool {
    let decoded = percent_decode_str(url).decode_utf8_lossy();
    redactor.redact(url) == url && redactor.redact(&decoded) == decoded.as_ref()
}

fn hidden_url(url: &str) -> String {
    format!("[REDACTED:{}]", url_id(url))
}

fn url_id(url: &str) -> String {
    digest(url.as_bytes())[..16].to_owned()
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CatalogError> + Send + 'static,
) -> Result<T, CatalogError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| CatalogError::Unavailable)?
}

#[cfg(test)]
mod tests;
