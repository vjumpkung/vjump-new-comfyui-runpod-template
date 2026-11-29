use std::{
    ffi::OsStr,
    fs::{self, File, FileTimes, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, SystemTime},
};

use application::files::FileError;
use domain::shared::RelativePath;
use sha2::{Digest, Sha256};
use tokio::{process::Command, sync::Mutex};

use super::root::FileRoot;

const CACHE_LIMIT: u64 = 500 * 1024 * 1024;
const MAX_THUMBNAIL: u64 = 1024 * 1024;
const FORMATS: &str = "jpeg_pipe,png_pipe,gif,webp_pipe,bmp_pipe,tiff_pipe,apng,matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,avi,mp3,wav,ogg,flac";

#[derive(Clone)]
pub(super) struct ThumbnailCache {
    root: PathBuf,
    processing: Arc<Mutex<()>>,
}

impl ThumbnailCache {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            processing: Arc::default(),
        }
    }

    pub(super) async fn get(
        &self,
        path: &RelativePath,
        input: File,
        metadata: &Metadata,
    ) -> Result<Vec<u8>, FileError> {
        let _processing = self.processing.lock().await;
        let name = cache_name(path, metadata);
        let root = self.root.clone();
        let cached_file = name.clone();
        if let Ok(Some(bytes)) =
            tokio::task::spawn_blocking(move || cached(&root, &cached_file).ok()).await
        {
            return Ok(bytes);
        }

        let bytes = render(input).await?;
        let root = self.root.clone();
        let bytes_for_cache = bytes.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if persist(&root, &name, &bytes_for_cache).is_err() {
                tracing::debug!("could not cache output thumbnail");
            }
        })
        .await;
        Ok(bytes)
    }
}

fn cache_name(path: &RelativePath, metadata: &Metadata) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(path.to_string());
    hash.update(metadata.len().to_le_bytes());
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok());
    hash.update(modified.map_or(0, |time| time.as_nanos()).to_le_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        hash.update(metadata.dev().to_le_bytes());
        hash.update(metadata.ino().to_le_bytes());
    }
    format!("{:x}.jpg", hash.finalize()).into()
}

fn cached(root: &Path, name: &Path) -> io::Result<Vec<u8>> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let file = FileRoot::open(root)?.regular_file(name)?;
    if file.metadata()?.len() > MAX_THUMBNAIL {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let _ = file.set_times(FileTimes::new().set_modified(SystemTime::now()));
    let mut bytes = Vec::new();
    file.take(MAX_THUMBNAIL + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_THUMBNAIL {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn persist(root: &Path, name: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(root)?;
    if !root.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let mut pending = tempfile::NamedTempFile::new_in(root)?;
    pending.write_all(bytes)?;
    pending.persist(root.join(name))?;

    let mut files = Vec::new();
    let mut total = 0u64;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension() == Some(OsStr::new("jpg")) && entry.file_type()?.is_file() {
            let metadata = entry.metadata()?;
            total = total.saturating_add(metadata.len());
            files.push((
                metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                metadata.len(),
                path,
            ));
        }
    }
    if total > CACHE_LIMIT {
        files.sort_unstable_by_key(|(modified, _, _)| *modified);
        for (_, size, path) in files {
            if fs::remove_file(path).is_ok() {
                total -= size;
            }
            if total <= CACHE_LIMIT {
                break;
            }
        }
    }
    Ok(())
}

async fn render(input: File) -> Result<Vec<u8>, FileError> {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.env_clear();
    for name in ["PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(name) {
            ffmpeg.env(name, value);
        }
    }
    // Input is the already opened regular-file descriptor. The demuxers can
    // seek in it, but cannot open other files, playlists or network URLs.
    ffmpeg
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "fd",
            "-format_whitelist",
            FORMATS,
            "-threads",
            "2",
            "-fd",
            "0",
            "-i",
            "fd:",
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-filter_threads",
            "1",
            "-vf",
            "scale=min(320\\,iw):min(320\\,ih):force_original_aspect_ratio=decrease",
            "-c:v",
            "mjpeg",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(10), ffmpeg.output())
        .await
        .map_err(|_| FileError::Missing)?
        .map_err(|_| FileError::Missing)?;
    if output.status.success()
        && output.stdout.starts_with(&[0xff, 0xd8])
        && output.stdout.len() as u64 <= MAX_THUMBNAIL
    {
        Ok(output.stdout)
    } else {
        Err(FileError::Missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires the runtime FFmpeg tools"]
    async fn generates_and_caches_thumbnails_for_images_and_seekable_video() {
        let fixture = tempfile::tempdir().unwrap();
        let cache_path = fixture.path().join("thumbs");
        let cache = ThumbnailCache::new(cache_path.clone());
        for (name, encoder) in [("image.png", "png"), ("video.mp4", "mpeg4")] {
            let input = fixture.path().join(name);
            assert!(
                Command::new("ffmpeg")
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=blue:size=640x360:rate=1:duration=1",
                        "-frames:v",
                        "1",
                        "-c:v",
                        encoder,
                    ])
                    .arg(&input)
                    .status()
                    .await
                    .unwrap()
                    .success()
            );
            let relative = RelativePath::new(name).unwrap();
            let metadata = input.metadata().unwrap();
            let bytes = cache
                .get(&relative, File::open(&input).unwrap(), &metadata)
                .await
                .unwrap();
            let cached_path = cache_path.join(cache_name(&relative, &metadata));
            assert_eq!(fs::read(&cached_path).unwrap(), bytes);
            let dimensions = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=width,height",
                    "-of",
                    "csv=s=x:p=0",
                ])
                .arg(cached_path)
                .output()
                .await
                .unwrap();
            assert!(dimensions.status.success());
            assert_eq!(
                String::from_utf8(dimensions.stdout).unwrap().trim(),
                "320x180"
            );
            // Supply an empty descriptor. A hit still returns the cached image.
            let empty = tempfile::tempfile().unwrap();
            assert_eq!(cache.get(&relative, empty, &metadata).await.unwrap(), bytes);
        }
    }
}
