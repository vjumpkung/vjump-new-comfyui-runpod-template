use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::shared::redact::Redactor;

use super::{
    CatalogError, CatalogSource, INDEX_LIMIT, LIST_LIMIT, LIST_TTL, LastGood, ResourceList, digest,
    exact_url_is_persistable, now_ms, parse::Index, persisted_resource_url, plain_public_url,
};

const VERSION: u32 = 1;
const META_LIMIT: usize = 64 * 1024;
// The last-good index adds a version and warning count to the wire format.
const INDEX_CACHE_LIMIT: usize = INDEX_LIMIT + 128;
// The list cache adds timestamps and validation reasons to the bounded wire format.
const LIST_CACHE_LIMIT: usize = LIST_LIMIT + 256 * 1024;

#[derive(Clone)]
pub(super) struct Cache {
    root: PathBuf,
    source: String,
    source_digest: String,
    redactor: Arc<Redactor>,
}

#[derive(Deserialize, Serialize)]
struct IndexDocument {
    version: u32,
    warnings: u32,
    index: Index,
}

#[derive(Deserialize, Serialize)]
struct IndexMeta {
    version: u32,
    url: String,
    source_digest: String,
    index_digest: String,
    etag: Option<String>,
    fetched_at_ms: Option<u64>,
}

#[derive(Deserialize, Serialize)]
struct ListDocument {
    version: u32,
    url_digest: String,
    fetched_at_ms: u64,
    list: ResourceList,
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

impl Cache {
    pub(super) fn new(state_dir: &Path, url: &str, redactor: Arc<Redactor>) -> Self {
        Self {
            root: state_dir.join("catalog"),
            source: url.to_owned(),
            source_digest: digest(url.as_bytes()),
            redactor,
        }
    }

    pub(super) async fn load_index(&self) -> Option<LastGood> {
        let cache = self.clone();
        tokio::task::spawn_blocking(move || {
            let metadata = read_document::<IndexMeta>(&cache.root.join("meta.json"), META_LIMIT);
            let (mut data, bytes) = read_document::<IndexDocument>(
                &cache.root.join("model_packs.json"),
                INDEX_CACHE_LIMIT,
            )?;
            data.index.warnings += data.warnings;
            let meta = metadata
                .map(|(meta, _)| meta)
                .filter(|meta| meta.index_digest == digest(&bytes));
            let fetched_at_ms = meta.as_ref().and_then(|meta| meta.fetched_at_ms);
            let etag = meta
                .filter(|meta| meta.source_digest == cache.source_digest)
                .and_then(|meta| meta.etag);
            Some(LastGood {
                source: CatalogSource::Cache,
                index: data.index,
                fetched_at_ms,
                etag,
            })
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn save_index(&self, good: &LastGood) {
        let cache = self.clone();
        let mut index = good.index.clone();
        let etag = good.etag.clone();
        let fetched_at_ms = good.fetched_at_ms;
        run_write(move || {
            let source = plain_public_url(&cache.redactor, &cache.source);
            let mut omitted = 0;
            for category in &mut index.categories {
                category.name = cache.redactor.redact(&category.name).into_owned();
                let count = category.packs.len();
                category
                    .packs
                    .retain(|pack| exact_url_is_persistable(&cache.redactor, &pack.url));
                omitted += (count - category.packs.len()) as u32;
                for pack in &mut category.packs {
                    pack.name = cache.redactor.redact(&pack.name).into_owned();
                }
            }
            index.warnings += omitted;
            let etag = etag.filter(|tag| {
                omitted == 0 && source == cache.source && cache.redactor.redact(tag) == tag.as_str()
            });
            let data = encode(
                &IndexDocument {
                    version: VERSION,
                    warnings: index.warnings,
                    index,
                },
                INDEX_CACHE_LIMIT,
            )?;
            let meta = encode(
                &IndexMeta {
                    version: VERSION,
                    url: source.to_owned(),
                    source_digest: cache.source_digest,
                    index_digest: digest(&data),
                    etag,
                    fetched_at_ms,
                },
                META_LIMIT,
            )?;
            atomic_write(
                &cache.root.join("model_packs.json"),
                &data,
                INDEX_CACHE_LIMIT,
            )?;
            atomic_write(&cache.root.join("meta.json"), &meta, META_LIMIT)
        })
        .await;
    }

    pub(super) async fn load_list(&self, id: &str) -> Option<ResourceList> {
        let path = self.list_path(id);
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let (document, _) = read_document::<ListDocument>(&path, LIST_CACHE_LIMIT)?;
            let age = Duration::from_millis(now_ms().checked_sub(document.fetched_at_ms)?);
            (age < LIST_TTL && id == document.url_digest).then_some(document.list)
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn save_list(&self, id: &str, list: &ResourceList) {
        let path = self.list_path(id);
        let cache = self.clone();
        let id = id.to_owned();
        let mut list = list.clone();
        run_write(move || {
            // The original URLs must remain usable. Skip this disk entry when one is private.
            for item in &mut list.items {
                let Some(url) = persisted_resource_url(&cache.redactor, &item.url) else {
                    return Ok(());
                };
                if cache.redactor.redact(&item.category) != item.category.as_str() {
                    return Ok(());
                }
                item.name = cache.redactor.redact(&item.name).into_owned();
                item.url = url;
            }
            let data = encode(
                &ListDocument {
                    version: VERSION,
                    url_digest: id,
                    fetched_at_ms: now_ms(),
                    list,
                },
                LIST_CACHE_LIMIT,
            )?;
            atomic_write(&path, &data, LIST_CACHE_LIMIT)
        })
        .await;
    }

    fn list_path(&self, id: &str) -> PathBuf {
        self.root.join("lists").join(format!("{}.json", &id[..16]))
    }
}

fn read_document<T: DeserializeOwned>(path: &Path, limit: usize) -> Option<(T, Vec<u8>)> {
    let bytes = read_bounded(path, limit).ok()?;
    match serde_json::from_slice::<Version>(&bytes).ok()?.version {
        VERSION => Some((serde_json::from_slice(&bytes).ok()?, bytes)),
        version if version > VERSION => {
            let _ = quarantine(path, version);
            None
        }
        _ => None,
    }
}

pub(super) fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, CatalogError> {
    let metadata = fs::metadata(path).map_err(|_| CatalogError::Unavailable)?;
    if !metadata.is_file() {
        return Err(CatalogError::Unavailable);
    }
    if metadata.len() > limit as u64 {
        return Err(CatalogError::TooLarge);
    }
    let mut data = Vec::new();
    File::open(path)
        .map_err(|_| CatalogError::Unavailable)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| CatalogError::Unavailable)?;
    if data.len() > limit {
        return Err(CatalogError::TooLarge);
    }
    Ok(data)
}

fn encode(document: &impl Serialize, limit: usize) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(document)?;
    if bytes.len() > limit {
        return Err(io::Error::other("catalog cache size limit exceeded"));
    }
    Ok(bytes)
}

fn quarantine(path: &Path, version: u32) -> io::Result<()> {
    let backup = path.with_extension(format!("json.bak-{}", now_ms()));
    let result = fs::rename(path, backup);
    tracing::warn!(
        version,
        moved = result.is_ok(),
        "found a newer catalog cache document"
    );
    result
}

fn atomic_write(path: &Path, data: &[u8], limit: usize) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing cache directory"))?;
    fs::create_dir_all(parent)?;
    match read_bounded(path, limit) {
        Ok(existing) => {
            if let Ok(version) = serde_json::from_slice::<Version>(&existing)
                && version.version > VERSION
            {
                quarantine(path, version.version)?;
            }
        }
        Err(_) if path.exists() => return Err(io::Error::other("could not inspect catalog cache")),
        Err(_) => {}
    }
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

async fn run_write(work: impl FnOnce() -> io::Result<()> + Send + 'static) {
    if !matches!(tokio::task::spawn_blocking(work).await, Ok(Ok(()))) {
        tracing::warn!("could not persist the catalog cache");
    }
}
