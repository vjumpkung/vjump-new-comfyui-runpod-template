//! Static web UI (FR-BE-CFG-4, NFR-SEC-3): `WEB_DIST` served through `ServeDir` with a
//! containment-checking backend, a lexical path guard in front, precompressed `.br`/`.gz`
//! variants, cache headers, and an `index.html` fallback for client-side routes.
//!
//! Defense in depth for traversal:
//! 1. [`guard`] rejects `..`, encoded separators, backslashes, NUL and empty segments with
//!    404 before `ServeDir` sees the request (`ServeDir` would call the fallback, and the
//!    fallback would answer `index.html`).
//! 2. [`ContainedBackend`] canonicalizes every path `ServeDir` opens, `.br` and `.gz`
//!    variants included, and refuses anything that resolves outside `WEB_DIST`.

use std::{
    convert::Infallible,
    future::Future,
    io,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use axum::{
    Router,
    body::Body,
    extract::Request,
    http::{HeaderValue, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use domain::shared::SafeName;
use infrastructure::fs::{PathNotContained, metadata_contained, open_contained};
use percent_encoding::percent_decode_str;
use tokio::io::{AsyncRead, AsyncSeek, ReadBuf};
use tower::service_fn;
use tower_http::services::{
    ServeDir,
    fs::{Backend, File as ServedFile, ServeFileSystemResponseBody},
};

const ASSETS_PREFIX: &str = "/assets/";
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const NO_CACHE: &str = "no-cache";

/// Router that serves `web_dist` for every path it receives.
///
/// A missing `web_dist` is not an error: every path then answers 404.
pub(super) fn router(web_dist: PathBuf) -> Router {
    let backend = ContainedBackend {
        root: Arc::new(web_dist.clone()),
    };
    let index = ServeDir::with_backend(&web_dist, backend.clone())
        .precompressed_br()
        .precompressed_gzip();
    // Client-side routes get `index.html`; a missing hashed asset must stay a 404.
    let spa_fallback = service_fn(move |mut request: Request| {
        let mut index = index.clone();
        async move {
            if is_assets_path(request.uri().path()) {
                return Ok::<_, Infallible>(not_found());
            }
            *request.uri_mut() = Uri::from_static("/");
            Ok(file_response(index.try_call(request).await))
        }
    });
    let files = ServeDir::with_backend(&web_dist, backend)
        .precompressed_br()
        .precompressed_gzip()
        .redirect_to_trailing_slash(false)
        .fallback(spa_fallback);
    let files = service_fn(move |request: Request| {
        let mut files = files.clone();
        async move { Ok::<_, Infallible>(file_response(files.try_call(request).await)) }
    });
    Router::new()
        .fallback_service(files)
        .layer(middleware::from_fn(cache_control))
        .layer(middleware::from_fn(guard))
}

fn file_response(result: io::Result<Response<ServeFileSystemResponseBody>>) -> Response {
    match result {
        Ok(response) => response.map(Body::new),
        // ServeDir retries missing variants and invokes its SPA fallback for ordinary misses.
        // The containment error reaches try_call intact and goes straight to a 404.
        Err(error)
            if error
                .get_ref()
                .is_some_and(|err| err.is::<PathNotContained>())
                || matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                )
                || (cfg!(unix) && error.kind() == io::ErrorKind::NotADirectory) =>
        {
            not_found()
        }
        Err(error) => {
            tracing::error!(%error, "Failed to read file");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn is_assets_path(path: &str) -> bool {
    path.starts_with(ASSETS_PREFIX) || path == "/assets"
}

fn not_found() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// Answers 404 to any raw request path that is not a plain relative path under the web root.
async fn guard(request: Request, next: Next) -> Response {
    if is_safe_request_path(request.uri().path()) {
        next.run(request).await
    } else {
        not_found()
    }
}

/// Hashed assets are immutable; everything else, including `index.html`, `boot.js` and every
/// 404, must be revalidated.
async fn cache_control(request: Request, next: Next) -> Response {
    let hashed_asset = request.uri().path().starts_with(ASSETS_PREFIX);
    let mut response = next.run(request).await;
    let cacheable = response.status().is_success() || response.status() == StatusCode::NOT_MODIFIED;
    let value = if hashed_asset && cacheable {
        IMMUTABLE
    } else {
        NO_CACHE
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    response
}

/// Lexical check of the raw (still percent-encoded) request path.
///
/// Every segment is percent-decoded and must be a valid [`SafeName`], which rejects `.`,
/// `..`, `/`, `\`, NUL and other control characters (so `%2e%2e`, `%2f` and `%5c` are caught
/// after decoding). Empty segments are rejected, except one trailing empty segment
/// (`/dir/`) and the root path `/`.
pub(super) fn is_safe_request_path(path: &str) -> bool {
    let Some(relative) = path.strip_prefix('/') else {
        return false;
    };
    let mut segments: Vec<&str> = relative.split('/').collect();
    if segments.last() == Some(&"") {
        segments.pop();
    }
    segments.into_iter().all(|segment| {
        percent_decode_str(segment)
            .decode_utf8()
            .is_ok_and(|decoded| SafeName::new(decoded).is_ok())
    })
}

type BoxFuture<T> = Pin<Box<dyn Future<Output = io::Result<T>> + Send>>;

/// `ServeDir` backend that opens files only if they resolve inside the web root.
#[derive(Clone)]
struct ContainedBackend {
    root: Arc<PathBuf>,
}

impl Backend for ContainedBackend {
    type File = ContainedFile;
    type Metadata = std::fs::Metadata;
    type OpenFuture = BoxFuture<ContainedFile>;
    type MetadataFuture = BoxFuture<std::fs::Metadata>;

    fn open(&self, path: PathBuf) -> Self::OpenFuture {
        let root = Arc::clone(&self.root);
        Box::pin(async move { open_contained(&root, &path).await.map(ContainedFile) })
    }

    fn metadata(&self, path: PathBuf) -> Self::MetadataFuture {
        let root = Arc::clone(&self.root);
        Box::pin(async move { metadata_contained(&root, &path).await })
    }
}

/// An opened file. `tower_http`'s own wrapper has a private field, so this is the same
/// thin newtype over [`tokio::fs::File`].
struct ContainedFile(tokio::fs::File);

impl AsyncRead for ContainedFile {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(context, buffer)
    }
}

impl AsyncSeek for ContainedFile {
    fn start_seek(mut self: Pin<&mut Self>, position: io::SeekFrom) -> io::Result<()> {
        Pin::new(&mut self.0).start_seek(position)
    }

    fn poll_complete(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<u64>> {
        Pin::new(&mut self.0).poll_complete(context)
    }
}

impl ServedFile for ContainedFile {
    type Metadata = std::fs::Metadata;
    type MetadataFuture<'a> =
        Pin<Box<dyn Future<Output = io::Result<std::fs::Metadata>> + Send + 'a>>;

    fn metadata(&self) -> Self::MetadataFuture<'_> {
        Box::pin(self.0.metadata())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths_are_safe() {
        for path in [
            "/",
            "/index.html",
            "/assets/app-abc123.js",
            "/some/spa/path",
            "/some/spa/path/",
            "/with%20space/file.txt",
            "/ไทย/ok",
            "/.well-known/x",
        ] {
            assert!(is_safe_request_path(path), "{path}");
        }
    }

    #[test]
    fn traversal_and_malformed_paths_are_unsafe() {
        for path in [
            "",
            "etc/passwd",
            "/../etc/passwd",
            "/a/../b",
            "/./a",
            "/%2e%2e/etc/passwd",
            "/%2E%2E/etc/passwd",
            "/%2e%2e%2fetc%2fpasswd",
            "/%2E%2E%2Fetc%2Fpasswd",
            "/a/..%5c..%5cetc",
            "/a\\b",
            "/a%5Cb",
            "//etc/passwd",
            "/a//b",
            "/a//",
            "/a%00b",
            "/%00",
            "/%ff",
            "/a/%2e",
            "/con",
            "/trailing./x",
        ] {
            assert!(!is_safe_request_path(path), "{path}");
        }
    }

    #[test]
    fn assets_paths_are_recognized() {
        assert!(is_assets_path("/assets/a.js"));
        assert!(is_assets_path("/assets"));
        assert!(!is_assets_path("/assetsx/a.js"));
        assert!(!is_assets_path("/other/assets/a.js"));
    }
}
