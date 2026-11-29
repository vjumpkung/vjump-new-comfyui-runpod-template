use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use application::acquisition::{ConflictPolicy, DownloadMode};
use domain::{
    acquisition::{
        Category, DownloadFailure, DownloadJob, EngineKind, ExpectedHash, FailureCode, JobId,
        JobState, Progress, Provider, Verified,
    },
    shared::SafeName,
};
use serde::{Deserialize, Serialize};

use super::{Record, files::Target, now_ms};

const VERSION: u64 = 1;

pub(super) struct Store {
    path: PathBuf,
}

impl Store {
    pub(super) fn open(state_dir: &Path) -> io::Result<(Self, Vec<Record>)> {
        fs::create_dir_all(state_dir)?;
        let store = Self {
            path: state_dir.join("downloads.json"),
        };
        let value: serde_json::Value = match File::open(&store.path) {
            Ok(file) => serde_json::from_reader(io::BufReader::new(file))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((store, Vec::new()));
            }
            Err(error) => return Err(error),
        };
        match value.get("version").and_then(serde_json::Value::as_u64) {
            Some(VERSION) => (),
            Some(version) if version > VERSION => {
                let backup = store
                    .path
                    .with_file_name(format!("downloads.json.bak-{}", now_ms()));
                fs::rename(&store.path, backup)?;
                tracing::warn!(version, "moved aside newer download history");
                return Ok((store, Vec::new()));
            }
            _ => return Err(invalid_state()),
        }
        let history: History = serde_json::from_value(value)?;
        let records = history
            .jobs
            .into_iter()
            .map(StoredJob::into_record)
            .collect::<io::Result<Vec<_>>>()?;
        let mut ids = std::collections::HashSet::new();
        if records.len() > super::HISTORY_LIMIT
            || records.iter().any(|record| !ids.insert(record.job.id))
        {
            return Err(invalid_state());
        }
        Ok((store, records))
    }

    pub(super) fn save(&self, records: &[Record]) -> io::Result<()> {
        let history = History {
            version: VERSION,
            jobs: records.iter().map(StoredJob::from_record).collect(),
        };
        let temp = self
            .path
            .with_file_name(format!("downloads.json.{}.tmp", std::process::id()));
        match fs::remove_file(&temp) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            serde_json::to_writer(&mut file, &history)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        } else if let Some(parent) = self.path.parent()
            && sync_directory(parent).is_err()
        {
            tracing::warn!("could not sync download history directory");
        }
        result
    }
}

#[cfg(unix)]
pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
pub(super) fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn invalid_state() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid download history")
}

macro_rules! stored_enum {
    ($stored:ident, $domain:ident, $($value:ident $(=> $wire:literal)?),+ $(,)?) => {
        #[derive(Clone, Copy, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum $stored {
            $($(#[serde(rename = $wire)])? $value),+
        }

        impl From<$domain> for $stored {
            fn from(value: $domain) -> Self {
                match value {
                    $($domain::$value => Self::$value),+
                }
            }
        }

        impl From<$stored> for $domain {
            fn from(value: $stored) -> Self {
                match value {
                    $($stored::$value => Self::$value),+
                }
            }
        }
    };
}

stored_enum!(
    StateValue,
    JobState,
    Queued,
    Resolving,
    Downloading,
    Verifying,
    Completed,
    Paused,
    Failed,
    Cancelled
);
stored_enum!(ProviderValue, Provider, CivitAi => "civitai", HuggingFace => "huggingface", GoogleDrive => "gdrive", Direct);
stored_enum!(EngineValue, EngineKind, Aria2, Hf, Gdown);
stored_enum!(
    FailureValue,
    FailureCode,
    TokenRequired,
    Forbidden,
    NotFound,
    Network,
    Integrity,
    DiskFull,
    Unsupported,
    Engine,
    CancelledByRestart
);
stored_enum!(VerifiedValue, Verified, Sha256, Size, Unverified);
stored_enum!(ModeValue, DownloadMode, Custom, Batch);
stored_enum!(PolicyValue, ConflictPolicy, Overwrite, KeepBoth, Skip);

#[derive(Serialize, Deserialize)]
struct History {
    version: u64,
    jobs: Vec<StoredJob>,
}

#[derive(Serialize, Deserialize)]
struct StoredFailure {
    code: FailureValue,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    needed_bytes: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct StoredTarget {
    directory: PathBuf,
    name: String,
    expected_size: Option<u64>,
    expected_hash: Option<String>,
    overwrite: bool,
    staged_size: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct StoredJob {
    id: String,
    name: String,
    url_redacted: String,
    category: String,
    provider: ProviderValue,
    engine: EngineValue,
    state: StateValue,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<StoredFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dest_rel: Option<String>,
    bytes_done: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed_bps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    eta_s: Option<u64>,
    estimated: bool,
    verified: Option<VerifiedValue>,
    created_ms: u64,
    updated_ms: u64,
    attempts: u32,
    source_key: String,
    resolved_key: Option<String>,
    restartable: bool,
    held: bool,
    resume_partial: bool,
    custom_name: Option<String>,
    mode: ModeValue,
    on_conflict: Option<PolicyValue>,
    target: Option<StoredTarget>,
}

impl StoredJob {
    fn from_record(record: &Record) -> Self {
        let job = &record.job;
        Self {
            id: job.id.to_string(),
            name: job.name.clone(),
            url_redacted: job.url_redacted.clone(),
            category: job.category.to_string(),
            provider: job.provider.into(),
            engine: job.engine.into(),
            state: job.state.into(),
            failure: job.failure.map(|failure| StoredFailure {
                code: failure.code.into(),
                message: failure.message(),
                needed_bytes: failure.needed_bytes,
            }),
            file_name: job.file_name.as_ref().map(ToString::to_string),
            dest_rel: job.dest_rel.clone(),
            bytes_done: job.progress.bytes_done,
            bytes_total: job.progress.bytes_total,
            speed_bps: job.progress.speed_bps,
            eta_s: job.progress.eta_s,
            estimated: job.progress.estimated,
            verified: job.verified.map(Into::into),
            created_ms: job.created_ms,
            updated_ms: job.updated_ms,
            attempts: job.attempts,
            source_key: record.source_key.clone(),
            resolved_key: record.resolved_key.clone(),
            restartable: record.restartable,
            held: record.held,
            resume_partial: record.resume_partial,
            custom_name: record.custom_name.as_ref().map(ToString::to_string),
            mode: record.mode.into(),
            on_conflict: record.on_conflict.map(Into::into),
            target: record.target.as_ref().map(|target| StoredTarget {
                directory: target.directory.clone(),
                name: target.name.to_string(),
                expected_size: target.expected_size,
                expected_hash: target
                    .expected_hash
                    .as_ref()
                    .map(|hash| hash.as_str().to_owned()),
                overwrite: target.overwrite,
                staged_size: target.staged_size,
            }),
        }
    }

    fn into_record(self) -> io::Result<Record> {
        let state: JobState = self.state.into();
        if (state == JobState::Failed) != self.failure.is_some()
            || ExpectedHash::new(&self.source_key).is_err()
            || self
                .resolved_key
                .as_ref()
                .is_some_and(|key| ExpectedHash::new(key).is_err())
        {
            return Err(invalid_state());
        }
        let target = self
            .target
            .map(|target| {
                if !target.directory.is_absolute() {
                    return Err(invalid_state());
                }
                Ok(Target {
                    directory: target.directory,
                    name: SafeName::new(target.name).map_err(|_| invalid_state())?,
                    expected_size: target.expected_size,
                    expected_hash: target
                        .expected_hash
                        .map(ExpectedHash::new)
                        .transpose()
                        .map_err(|_| invalid_state())?,
                    overwrite: target.overwrite,
                    staged_size: target.staged_size,
                })
            })
            .transpose()?;
        Ok(Record {
            job: DownloadJob {
                id: self.id.parse::<JobId>().map_err(|_| invalid_state())?,
                name: self.name,
                url_redacted: self.url_redacted,
                category: Category::new(self.category).map_err(|_| invalid_state())?,
                provider: self.provider.into(),
                engine: self.engine.into(),
                state,
                failure: self.failure.map(|failure| DownloadFailure {
                    code: failure.code.into(),
                    needed_bytes: failure.needed_bytes,
                }),
                file_name: self
                    .file_name
                    .map(SafeName::new)
                    .transpose()
                    .map_err(|_| invalid_state())?,
                dest_rel: self.dest_rel,
                progress: Progress {
                    bytes_done: self.bytes_done,
                    bytes_total: self.bytes_total,
                    speed_bps: self.speed_bps,
                    eta_s: self.eta_s,
                    estimated: self.estimated,
                },
                verified: self.verified.map(Into::into),
                created_ms: self.created_ms,
                updated_ms: self.updated_ms,
                attempts: self.attempts,
            },
            source_key: self.source_key,
            resolved_key: self.resolved_key,
            restartable: self.restartable,
            held: self.held,
            resume_partial: self.resume_partial,
            custom_name: self
                .custom_name
                .map(SafeName::new)
                .transpose()
                .map_err(|_| invalid_state())?,
            mode: self.mode.into(),
            on_conflict: self.on_conflict.map(Into::into),
            target,
        })
    }
}
