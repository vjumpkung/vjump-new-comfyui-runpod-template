//! Output files and model libraries. All request paths are relative to a
//! configured directory; staging directories are private to the download queue.

mod archive;
mod root;
mod thumbnail;

use std::{
    fs::{File, Metadata},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

use application::{
    acquisition::PortFuture,
    files::{FileError, FileInfo, FileScope, ManagedFiles},
};
use domain::{
    acquisition::Category,
    outputs::MediaKind,
    shared::{RelativePath, SafeName},
};

use crate::{
    categories::{CategoryMap, CategoryMapError},
    download_queue::STAGING,
    fs::PathNotContained,
};

pub use archive::{ZipDownload, zip_bytes};
use root::{Entries, FileRoot};
use thumbnail::ThumbnailCache;

/// A regular output file and its metadata, ready to stream.
pub struct OpenOutput {
    /// Open descriptor, already checked for containment.
    pub file: tokio::fs::File,
    /// File size in bytes.
    pub size: u64,
}

/// File adapter shared by the gallery, library and ZIP routes.
#[derive(Clone)]
pub struct FileStorage {
    output_path: PathBuf,
    categories: Arc<CategoryMap>,
    thumbnails: ThumbnailCache,
}

impl FileStorage {
    /// Opens targets on demand. Empty or missing configured directories are valid.
    pub fn new(output_path: PathBuf, state_dir: PathBuf, categories: Arc<CategoryMap>) -> Self {
        Self {
            output_path,
            categories,
            thumbnails: ThumbnailCache::new(state_dir.join("thumbs")),
        }
    }

    /// Starts a ZIP archive from the first readable file, without scanning the complete tree.
    pub async fn archive(&self) -> Result<ZipDownload, FileError> {
        archive::start(self.output_path.clone()).await
    }

    /// Opens an output file for streaming, including in-root file aliases.
    pub async fn output(&self, path: &RelativePath) -> Result<OpenOutput, FileError> {
        let (file, metadata) = self.open_output(path).await?;
        Ok(OpenOutput {
            file: tokio::fs::File::from_std(file),
            size: metadata.len(),
        })
    }

    /// Returns a cached or newly generated JPEG thumbnail.
    pub async fn thumbnail(&self, path: &RelativePath) -> Result<Vec<u8>, FileError> {
        if MediaKind::classify(basename(path)).0 == MediaKind::Other {
            return Err(FileError::Missing);
        }
        let (file, metadata) = self.open_output(path).await?;
        self.thumbnails.get(path, file, &metadata).await
    }

    async fn open_output(&self, path: &RelativePath) -> Result<(File, Metadata), FileError> {
        let root = self.output_path.clone();
        let path = path_for(path, true)?;
        blocking(move || {
            let root = FileRoot::open(&root)?;
            let file = root.regular_file(&root.resolve(&path)?)?;
            let metadata = file.metadata()?;
            Ok((file, metadata))
        })
        .await
    }

    async fn directory(&self, scope: FileScope<'_>) -> Result<(PathBuf, bool), FileError> {
        match scope {
            FileScope::Outputs => Ok((self.output_path.clone(), true)),
            FileScope::Library(category) => self
                .categories
                .location(category)
                .await
                .map(|path| (path, false))
                .map_err(|error| match error {
                    CategoryMapError::UnsafePath | CategoryMapError::NotDirectory => {
                        FileError::Missing
                    }
                    CategoryMapError::Io => FileError::Io,
                }),
        }
    }
}

impl ManagedFiles for FileStorage {
    fn list<'a>(
        &'a self,
        scope: FileScope<'a>,
        directory: Option<&'a RelativePath>,
    ) -> PortFuture<'a, Result<Vec<FileInfo>, FileError>> {
        Box::pin(async move {
            let (root, outputs) = self.directory(scope).await?;
            let folder = directory
                .map(|path| path_for(path, outputs))
                .transpose()?
                .unwrap_or_default();
            blocking(move || {
                let tree = match FileTree::new(&root, &folder, outputs) {
                    Ok(tree) => tree,
                    Err(error) if folder.as_os_str().is_empty() && is_missing(&error) => {
                        return Ok(Vec::new());
                    }
                    Err(error) => return Err(error),
                };
                let mut files = Vec::new();
                for item in tree {
                    let entry = item?;
                    files.push(file_info(entry.path, &entry.metadata));
                }
                files.sort_unstable_by(|a, b| {
                    a.path
                        .segments()
                        .iter()
                        .map(SafeName::as_str)
                        .cmp(b.path.segments().iter().map(SafeName::as_str))
                });
                Ok(files)
            })
            .await
        })
    }

    fn delete<'a>(
        &'a self,
        scope: FileScope<'a>,
        path: &'a RelativePath,
    ) -> PortFuture<'a, Result<(), FileError>> {
        Box::pin(async move {
            let (root, outputs) = self.directory(scope).await?;
            let path = path_for(path, outputs)?;
            blocking(move || {
                let root = FileRoot::open(&root)?;
                let resolved = if outputs {
                    root.resolve(&path)?
                } else {
                    path.clone()
                };
                root.regular_file(&resolved)?;
                root.delete(&path, outputs)
            })
            .await
        })
    }

    fn rename<'a>(
        &'a self,
        category: &'a Category,
        path: &'a RelativePath,
        new_name: &'a SafeName,
    ) -> PortFuture<'a, Result<FileInfo, FileError>> {
        Box::pin(async move {
            let (root, _) = self.directory(FileScope::Library(category)).await?;
            let old_path = path_for(path, false)?;
            let new_name = new_name.as_str().to_owned();
            if new_name.contains(':') || new_name == STAGING {
                return Err(FileError::Missing);
            }
            let new_path = old_path.with_file_name(&new_name);
            let new_path = relative_value(&new_path).ok_or(FileError::Missing)?;
            blocking(move || {
                let root = FileRoot::open(&root)?;
                let file = root.regular_file(&old_path)?;
                root.rename(&old_path, new_name.as_ref())?;
                Ok(file_info(new_path, &file.metadata()?))
            })
            .await
        })
    }
}

fn basename(path: &RelativePath) -> &str {
    path.segments()
        .last()
        .expect("RelativePath is non-empty")
        .as_str()
}

fn path_for(relative: &RelativePath, outputs: bool) -> Result<PathBuf, FileError> {
    let mut path = PathBuf::new();
    for segment in relative.segments() {
        let segment = segment.as_str();
        if segment.contains(':') || (!outputs && segment == STAGING) {
            return Err(FileError::Missing);
        }
        path.push(segment);
    }
    Ok(path)
}

fn relative_value(path: &Path) -> Option<RelativePath> {
    let names: Option<Vec<_>> = path
        .iter()
        .map(|name| name.to_str().filter(|name| !name.contains(':')))
        .collect();
    RelativePath::new(&names?.join("/")).ok()
}

fn file_info(path: RelativePath, metadata: &Metadata) -> FileInfo {
    let mtime_ms = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .and_then(|since_epoch| u64::try_from(since_epoch.as_millis()).ok())
        .unwrap_or_default();
    FileInfo {
        path,
        size: metadata.len(),
        mtime_ms,
    }
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, FileError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| FileError::Io)?
        .map_err(file_error)
}

fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::PermissionDenied
    ) || error
        .get_ref()
        .is_some_and(|source| source.is::<PathNotContained>())
        || is_symlink_error(error)
}

#[cfg(target_os = "linux")]
fn is_symlink_error(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

#[cfg(not(target_os = "linux"))]
fn is_symlink_error(_: &io::Error) -> bool {
    false
}

fn file_error(error: io::Error) -> FileError {
    if is_missing(&error) {
        FileError::Missing
    } else if error.kind() == io::ErrorKind::AlreadyExists {
        FileError::Conflict
    } else {
        FileError::Io
    }
}

struct FileTree {
    root: FileRoot,
    outputs: bool,
    stack: Vec<Folder>,
}

struct Folder {
    relative: PathBuf,
    resolved: PathBuf,
    entries: Entries,
}

struct FileEntry {
    path: RelativePath,
    file: File,
    metadata: Metadata,
}

impl FileTree {
    fn new(root: &Path, folder: &Path, outputs: bool) -> io::Result<Self> {
        let root = FileRoot::open(root)?;
        let resolved = if outputs {
            root.resolve(folder)?
        } else {
            folder.to_owned()
        };
        let entries = root.entries(&resolved)?;
        Ok(Self {
            root,
            outputs,
            stack: vec![Folder {
                relative: folder.to_owned(),
                resolved,
                entries,
            }],
        })
    }
}

impl Iterator for FileTree {
    type Item = io::Result<FileEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let folder = self.stack.last_mut()?;
            let Some(entry) = folder.entries.next() else {
                self.stack.pop();
                continue;
            };
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if is_missing(&error) => continue,
                Err(error) => return Some(Err(error)),
            };
            let Some(name) = entry.name.to_str() else {
                continue;
            };
            if name.contains(':')
                || SafeName::new(name).is_err()
                || (!self.outputs && (name == STAGING || entry.symlink))
            {
                continue;
            }
            let relative = folder.relative.join(name);
            let resolved = if entry.symlink {
                match self.root.resolve(&relative) {
                    Ok(resolved) => resolved,
                    Err(error) if is_missing(&error) => continue,
                    Err(error) => return Some(Err(error)),
                }
            } else {
                folder.resolved.join(name)
            };
            if entry.directory || entry.symlink {
                if self.stack.iter().any(|folder| folder.resolved == resolved) {
                    continue;
                }
                match self.root.entries(&resolved) {
                    Ok(entries) => {
                        self.stack.push(Folder {
                            relative,
                            resolved,
                            entries,
                        });
                        continue;
                    }
                    Err(error) if !is_missing(&error) => return Some(Err(error)),
                    Err(_) if entry.directory => continue,
                    Err(_) => {}
                }
            }
            let Some(path) = relative_value(&relative) else {
                continue;
            };
            let file = match self.root.regular_file(&resolved) {
                Ok(file) => file,
                Err(error) if is_missing(&error) => continue,
                Err(error) => return Some(Err(error)),
            };
            return Some(file.metadata().map(|metadata| FileEntry {
                path,
                file,
                metadata,
            }));
        }
    }
}
