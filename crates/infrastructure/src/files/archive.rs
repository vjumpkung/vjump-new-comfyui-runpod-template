use std::{
    io::{self, BufWriter, Cursor, Read, Write},
    path::{Path, PathBuf},
};

use application::files::FileError;
use tokio::sync::{mpsc, oneshot};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::{FileEntry, FileTree, file_error};

const CHUNK: usize = 256 * 1024;

/// Attachment metadata plus a bounded stream of stored ZIP bytes.
pub struct ZipDownload {
    /// Filename of the archive.
    pub filename: String,
    /// Cancels the producer when the HTTP body is dropped.
    pub chunks: mpsc::Receiver<io::Result<Vec<u8>>>,
}

pub(super) async fn start(root: PathBuf) -> Result<ZipDownload, FileError> {
    let mut random = [0; 4];
    getrandom::fill(&mut random).map_err(|_| FileError::Io)?;
    let filename = format!(
        "output_images_{}_{:08x}.zip",
        time::OffsetDateTime::now_utc().date(),
        u32::from_ne_bytes(random)
    );
    let (sender, chunks) = mpsc::channel(4);
    let (ready, started) = oneshot::channel();
    tokio::task::spawn_blocking(move || match first_entry(&root) {
        Ok((first, tree)) => {
            if ready.send(Ok(())).is_ok()
                && let Err(error) = write_archive(first, tree, sender.clone())
            {
                let _ = sender.blocking_send(Err(error));
            }
        }
        Err(error) => {
            let _ = ready.send(Err(file_error(error)));
        }
    });
    started.await.map_err(|_| FileError::Io)??;
    Ok(ZipDownload { filename, chunks })
}

fn first_entry(root: &Path) -> io::Result<(FileEntry, FileTree)> {
    let mut tree = FileTree::new(root, Path::new(""), true)?;
    let first = tree
        .next()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))??;
    Ok((first, tree))
}

fn write_archive(
    first: FileEntry,
    tree: FileTree,
    sender: mpsc::Sender<io::Result<Vec<u8>>>,
) -> io::Result<()> {
    let buffer = BufWriter::with_capacity(CHUNK, ChannelWriter(sender.clone()));
    let mut archive = ZipWriter::new_stream(buffer);
    let mut chunk = vec![0; CHUNK];
    for (index, entry) in std::iter::once(Ok(first)).chain(tree).enumerate() {
        let entry = entry?;
        let size = entry.metadata.len();
        archive.start_file(entry.path.to_string(), store_options(size))?;
        if index == 0 {
            // Send the first local header before touching any file contents.
            archive.flush()?;
        }
        // Snapshot each file's length at open so actively growing outputs cannot
        // extend the job indefinitely or outgrow a non-ZIP64 local header.
        let mut input = entry.file.take(size);
        loop {
            if sender.is_closed() {
                return Ok(());
            }
            let len = input.read(&mut chunk)?;
            if len == 0 {
                break;
            }
            archive.write_all(&chunk[..len])?;
        }
    }
    archive.finish()?.into_inner().flush()
}

fn store_options(size: u64) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(size >= u64::from(u32::MAX))
}

struct ChannelWriter(mpsc::Sender<io::Result<Vec<u8>>>);

impl Write for ChannelWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.0.is_closed() {
            let _ = self.0.blocking_send(Ok(bytes.to_vec()));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Builds a stored ZIP of a bounded set of named diagnostic snapshots.
pub fn zip_bytes(entries: &[(&str, &[u8])]) -> io::Result<Vec<u8>> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        archive.start_file(*name, store_options(bytes.len() as u64))?;
        archive.write_all(bytes)?;
    }
    Ok(archive.finish()?.into_inner())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use zip::ZipArchive;

    #[tokio::test]
    async fn output_zip_preserves_relative_paths_and_stored_bytes() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("sub")).unwrap();
        fs::write(root.path().join("sub").join("ไทย.png"), "file contents").unwrap();

        let mut download = start(root.path().to_owned()).await.unwrap();
        assert!(download.filename.starts_with("output_images_"));
        assert!(download.filename.ends_with(".zip"));
        let mut bytes = Vec::new();
        while let Some(chunk) = download.chunks.recv().await {
            bytes.extend(chunk.unwrap());
        }
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut member = archive.by_name("sub/ไทย.png").unwrap();
        assert_eq!(member.compression(), CompressionMethod::Stored);
        let mut contents = String::new();
        member.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "file contents");
    }

    #[tokio::test]
    async fn missing_and_empty_output_folders_have_no_archive() {
        let root = tempfile::tempdir().unwrap();
        for folder in [root.path().to_owned(), root.path().join("missing")] {
            assert!(matches!(start(folder).await, Err(FileError::Missing)));
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn five_gib_fixture_produces_a_zip64_header_within_one_second() {
        use std::time::Instant;

        let root = tempfile::tempdir().unwrap();
        fs::File::create(root.path().join("sparse"))
            .unwrap()
            .set_len(5 * 1024 * 1024 * 1024)
            .unwrap();
        let started = Instant::now();
        let mut result = start(root.path().to_owned()).await.unwrap();
        let header = result.chunks.recv().await.unwrap().unwrap();
        let elapsed = started.elapsed();
        println!("5 GiB fixture first ZIP bytes after {:.3?}", elapsed);
        assert!(elapsed < std::time::Duration::from_secs(1));
        assert_eq!(&header[..4], b"PK\x03\x04");
        assert_eq!(&header[4..6], &45u16.to_le_bytes());
        drop(result);
    }
}
