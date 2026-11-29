//! Environment configuration for the model catalog and downloads.

use std::{path::PathBuf, time::Duration};

use reqwest::Url;

use super::{Reader, runtime::parse_switch};

const MODEL_PACKS_URL: &str = "MODEL_PACKS_URL";
const MODEL_PACKS_TTL_SECS: &str = "MODEL_PACKS_TTL_SECS";
const STATE_DIR: &str = "STATE_DIR";
const RESOURCE_PATH: &str = "RESOURCE_PATH";
const DOWNLOAD_CONCURRENCY: &str = "DOWNLOAD_CONCURRENCY";
const DOWNLOAD_AUTORESUME: &str = "DOWNLOAD_AUTORESUME";
const LEGACY_PACKS_URL: &str = concat!(
    "https://raw.githubusercontent.com/vjumpkung/vjumpkung-sd-ui-manager-backend/",
    "refs/heads/main/resources/comfy_model_packs.json"
);

pub(super) fn is_known_key(key: &str) -> bool {
    matches!(
        key,
        MODEL_PACKS_URL
            | MODEL_PACKS_TTL_SECS
            | STATE_DIR
            | RESOURCE_PATH
            | DOWNLOAD_CONCURRENCY
            | DOWNLOAD_AUTORESUME
    )
}

/// Typed settings for the catalog, model destination and persistent download queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadsConfig {
    /// HTTP(S) or operator-configured absolute file URL for the pack index.
    pub catalog_url: String,
    /// Minimum age before refreshing a cached index.
    pub catalog_ttl: Duration,
    /// Directory holding catalog and queue state.
    pub state_dir: PathBuf,
    /// Root for model categories not defined in ComfyUI's YAML map.
    pub resource_path: PathBuf,
    /// Maximum number of jobs transferring concurrently.
    pub concurrency: usize,
    /// Resume eligible active jobs after a manager restart.
    pub autoresume: bool,
}

impl DownloadsConfig {
    pub(super) fn read(reader: &mut Reader) -> Self {
        let default_url = LEGACY_PACKS_URL.to_owned();
        let ttl_seconds = reader.parsed(MODEL_PACKS_TTL_SECS, 600, |text| {
            text.parse::<u32>()
                .map_err(|_| "must be a nonnegative number of seconds".to_owned())
        });
        Self {
            catalog_url: reader.parsed(MODEL_PACKS_URL, default_url, parse_source),
            catalog_ttl: Duration::from_secs(u64::from(ttl_seconds)),
            state_dir: reader
                .text(STATE_DIR, "/notebooks/my-runpod-volume/.vjump-manager")
                .into(),
            resource_path: reader
                .text(RESOURCE_PATH, "/notebooks/my-runpod-volume/models")
                .into(),
            concurrency: reader.parsed(DOWNLOAD_CONCURRENCY, 3, |text| {
                text.parse::<usize>()
                    .ok()
                    .filter(|count| (1..=500).contains(count))
                    .ok_or_else(|| "must be an integer from 1 to 500".to_owned())
            }),
            autoresume: reader.parsed(DOWNLOAD_AUTORESUME, true, parse_switch),
        }
    }
}

fn parse_source(text: &str) -> Result<String, String> {
    const MESSAGE: &str = "must be an absolute HTTP(S) or local file URL without credentials";
    if text.len() > 2048 {
        return Err(MESSAGE.to_owned());
    }
    let url = Url::parse(text).map_err(|_| MESSAGE.to_owned())?;
    let valid = match url.scheme() {
        "http" | "https" => {
            url.host().is_some() && url.username().is_empty() && url.password().is_none()
        }
        "file" => url.host().is_none() && url.to_file_path().is_ok_and(|path| path.is_absolute()),
        _ => false,
    };
    if valid {
        Ok(url.into())
    } else {
        Err(MESSAGE.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn defaults_match_the_container() {
        let downloads = Config::from_vars([] as [(&str, &str); 0])
            .unwrap()
            .downloads;
        assert_eq!(downloads.catalog_url, LEGACY_PACKS_URL);
        assert_eq!(downloads.catalog_ttl, Duration::from_secs(600));
        assert_eq!(
            downloads.state_dir,
            PathBuf::from("/notebooks/my-runpod-volume/.vjump-manager")
        );
        assert_eq!(
            downloads.resource_path,
            PathBuf::from("/notebooks/my-runpod-volume/models")
        );
        assert_eq!(downloads.concurrency, 3);
        assert!(downloads.autoresume);
    }

    #[test]
    fn accepts_an_absolute_local_file_and_explicit_queue_settings() {
        let fixture = tempfile::tempdir().unwrap();
        let url = Url::from_file_path(fixture.path().join("packs.json")).unwrap();
        let downloads = Config::from_vars([
            (MODEL_PACKS_URL, url.as_str()),
            (MODEL_PACKS_TTL_SECS, "0"),
            (DOWNLOAD_CONCURRENCY, "2"),
            (DOWNLOAD_AUTORESUME, "0"),
        ])
        .unwrap()
        .downloads;
        assert_eq!(downloads.catalog_url, url.as_str());
        assert_eq!(downloads.catalog_ttl, Duration::ZERO);
        assert_eq!(downloads.concurrency, 2);
        assert!(!downloads.autoresume);
    }

    #[test]
    fn rejects_invalid_settings_and_never_echoes_url_credentials() {
        let error = Config::from_vars([
            (MODEL_PACKS_URL, "https://operator:canary@example.invalid/"),
            (MODEL_PACKS_TTL_SECS, "-1"),
            (DOWNLOAD_CONCURRENCY, "0"),
            (DOWNLOAD_AUTORESUME, "yes"),
        ])
        .unwrap_err();
        assert_eq!(error.problems.len(), 4);
        assert!(!error.to_string().contains("canary"));
    }
}
