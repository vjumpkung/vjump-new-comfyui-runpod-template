//! Path containment (NFR-SEC-3): a request path is served only if, after symlink
//! resolution, it is still inside its allowed root.
//!
//! Both functions report [`PathNotContained`] as the source of the I/O error when a
//! path escapes the root, so callers can distinguish an escape from a missing file.

use std::{
    io,
    path::{Path, PathBuf},
};

/// The path resolves outside its root or passes through a symlink that cannot be resolved.
#[derive(Debug, thiserror::Error)]
#[error("path could not be resolved inside its root")]
pub struct PathNotContained;

/// Opens `path` for reading if it resolves to a location inside `root`.
pub async fn open_contained(root: &Path, path: &Path) -> io::Result<tokio::fs::File> {
    let resolved = resolve_contained(root, path).await?;
    tokio::fs::File::open(resolved).await
}

/// Reads the metadata of `path` if it resolves to a location inside `root`.
pub async fn metadata_contained(root: &Path, path: &Path) -> io::Result<std::fs::Metadata> {
    let resolved = resolve_contained(root, path).await?;
    tokio::fs::metadata(resolved).await
}

async fn resolve_contained(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let root = tokio::fs::canonicalize(root).await?;
    let resolved = tokio::fs::canonicalize(path).await;
    match &resolved {
        Ok(path) if !path.starts_with(&root) => return Err(io::Error::other(PathNotContained)),
        Err(_) => {
            // A missing leaf can hide an escaping symlink higher up the path.
            for ancestor in path.ancestors() {
                if ancestor != path
                    && let Ok(parent) = tokio::fs::canonicalize(ancestor).await
                {
                    if !parent.starts_with(&root) {
                        return Err(io::Error::other(PathNotContained));
                    }
                    break;
                }
                if tokio::fs::symlink_metadata(ancestor)
                    .await
                    .is_ok_and(|metadata| metadata.is_symlink())
                {
                    return Err(io::Error::other(PathNotContained));
                }
            }
        }
        Ok(_) => {}
    }
    resolved
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    /// `root/web/{index.html, sub/page.txt}` plus `root/secret.txt` outside the web root.
    fn fixture() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let web = dir.path().join("web");
        fs::create_dir_all(web.join("sub")).unwrap();
        fs::write(web.join("index.html"), "<html>").unwrap();
        fs::write(web.join("sub").join("page.txt"), "page").unwrap();
        fs::write(dir.path().join("secret.txt"), "secret").unwrap();
        (dir, web)
    }

    #[tokio::test]
    async fn opens_and_stats_files_inside_the_root() {
        let (_dir, web) = fixture();
        let file = open_contained(&web, &web.join("sub").join("page.txt"))
            .await
            .unwrap();
        assert_eq!(file.metadata().await.unwrap().len(), 4);
        let meta = metadata_contained(&web, &web.join("index.html"))
            .await
            .unwrap();
        assert!(meta.is_file());
        assert!(
            metadata_contained(&web, &web.join("sub"))
                .await
                .unwrap()
                .is_dir()
        );
        assert!(metadata_contained(&web, &web).await.unwrap().is_dir());
    }

    #[tokio::test]
    async fn missing_paths_are_not_found() {
        let (_dir, web) = fixture();
        let error = open_contained(&web, &web.join("nope.html"))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        let error = metadata_contained(&web, &web.join("nope"))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn a_missing_root_is_not_found() {
        let (dir, _web) = fixture();
        let missing = dir.path().join("missing-root");
        let error = open_contained(&missing, &missing.join("x"))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn lexical_escapes_report_containment_errors() {
        let (_dir, web) = fixture();
        let escape = web.join("..").join("secret.txt");
        let error = open_contained(&web, &escape).await.unwrap_err();
        assert!(error.downcast::<PathNotContained>().is_ok());
        let error = metadata_contained(&web, &web.join("..")).await.unwrap_err();
        assert!(error.downcast::<PathNotContained>().is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinks_pointing_outside_the_root_report_containment_errors() {
        use std::os::unix::fs::symlink;

        let (dir, web) = fixture();
        symlink(dir.path().join("secret.txt"), web.join("link.txt")).unwrap();
        symlink(dir.path(), web.join("up")).unwrap();
        for target in [web.join("link.txt"), web.join("up").join("secret.txt")] {
            let error = open_contained(&web, &target).await.unwrap_err();
            assert!(error.downcast::<PathNotContained>().is_ok(), "{target:?}");
            let error = metadata_contained(&web, &target).await.unwrap_err();
            assert!(error.downcast::<PathNotContained>().is_ok(), "{target:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn symlinks_staying_inside_the_root_are_served() {
        use std::os::unix::fs::symlink;

        let (_dir, web) = fixture();
        symlink(web.join("index.html"), web.join("alias.html")).unwrap();
        assert!(open_contained(&web, &web.join("alias.html")).await.is_ok());
    }
}
