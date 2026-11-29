//! `STATE_DIR/node_jobs.json`: `{version, jobs}`, oldest job first (`04-contracts.md` section 7).
//!
//! The job fields use the LEG names. Each item also keeps a private `created_dir` flag, which
//! no contract carries. Writes are atomic (NFR-REL-2): a crash leaves the old or the new file.

use std::{
    borrow::Cow,
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use domain::custom_nodes::{
    DependencyMethod, MAX_URLS, NodeInstallItem, NodeInstallJob, NodeItemStatus, NodeJobStatus,
};
use serde::{Deserialize, Serialize};

/// The file this manager reads and writes.
const VERSION: u64 = 1;
const FILE_NAME: &str = "node_jobs.json";

pub(super) fn file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(FILE_NAME)
}

#[derive(Serialize, Deserialize)]
struct State<'a> {
    version: u64,
    jobs: Vec<StoredJob<'a>>,
}

#[derive(Serialize, Deserialize)]
struct StoredJob<'a> {
    job_id: Cow<'a, str>,
    status: StoredJobStatus,
    message: Cow<'a, str>,
    restarted: bool,
    created_at: u64,
    results: Vec<StoredItem<'a>>,
}

#[derive(Serialize, Deserialize)]
struct StoredItem<'a> {
    index: u32,
    url: Cow<'a, str>,
    repository: Option<Cow<'a, str>>,
    status: StoredItemStatus,
    dependency_method: Option<StoredMethod>,
    message: Cow<'a, str>,
    logs: Vec<Cow<'a, str>>,
    /// Private: the job created this item's folder itself (D-48).
    #[serde(default)]
    created_dir: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredJobStatus {
    Queued,
    Running,
    Completed,
    Partial,
    Failed,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StoredItemStatus {
    Queued,
    Installing,
    Installed,
    AlreadyInstalled,
    Failed,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum StoredMethod {
    #[serde(rename = "none")]
    NoDependencies,
    #[serde(rename = "install.py")]
    InstallPy,
    #[serde(rename = "requirements.txt")]
    RequirementsTxt,
}

impl From<NodeJobStatus> for StoredJobStatus {
    fn from(status: NodeJobStatus) -> Self {
        match status {
            NodeJobStatus::Queued => Self::Queued,
            NodeJobStatus::Running => Self::Running,
            NodeJobStatus::Completed => Self::Completed,
            NodeJobStatus::Partial => Self::Partial,
            NodeJobStatus::Failed => Self::Failed,
        }
    }
}

impl From<StoredJobStatus> for NodeJobStatus {
    fn from(status: StoredJobStatus) -> Self {
        match status {
            StoredJobStatus::Queued => Self::Queued,
            StoredJobStatus::Running => Self::Running,
            StoredJobStatus::Completed => Self::Completed,
            StoredJobStatus::Partial => Self::Partial,
            StoredJobStatus::Failed => Self::Failed,
        }
    }
}

impl From<NodeItemStatus> for StoredItemStatus {
    fn from(status: NodeItemStatus) -> Self {
        match status {
            NodeItemStatus::Queued => Self::Queued,
            NodeItemStatus::Installing => Self::Installing,
            NodeItemStatus::Installed => Self::Installed,
            NodeItemStatus::AlreadyInstalled => Self::AlreadyInstalled,
            NodeItemStatus::Failed => Self::Failed,
        }
    }
}

impl From<StoredItemStatus> for NodeItemStatus {
    fn from(status: StoredItemStatus) -> Self {
        match status {
            StoredItemStatus::Queued => Self::Queued,
            StoredItemStatus::Installing => Self::Installing,
            StoredItemStatus::Installed => Self::Installed,
            StoredItemStatus::AlreadyInstalled => Self::AlreadyInstalled,
            StoredItemStatus::Failed => Self::Failed,
        }
    }
}

impl From<DependencyMethod> for StoredMethod {
    fn from(method: DependencyMethod) -> Self {
        match method {
            DependencyMethod::NoDependencies => Self::NoDependencies,
            DependencyMethod::InstallPy => Self::InstallPy,
            DependencyMethod::RequirementsTxt => Self::RequirementsTxt,
        }
    }
}

impl From<StoredMethod> for DependencyMethod {
    fn from(method: StoredMethod) -> Self {
        match method {
            StoredMethod::NoDependencies => Self::NoDependencies,
            StoredMethod::InstallPy => Self::InstallPy,
            StoredMethod::RequirementsTxt => Self::RequirementsTxt,
        }
    }
}

impl<'a> StoredJob<'a> {
    fn from_domain(job: &'a NodeInstallJob) -> Self {
        Self {
            job_id: Cow::Borrowed(job.id()),
            status: job.status().into(),
            message: Cow::Borrowed(job.message()),
            restarted: job.restarted(),
            created_at: job.created_at_ms(),
            results: job
                .items()
                .iter()
                .map(|item| StoredItem {
                    index: item.index(),
                    url: Cow::Borrowed(item.url()),
                    repository: item.repository().map(Cow::Borrowed),
                    status: item.status().into(),
                    dependency_method: item.dependency_method().map(Into::into),
                    message: Cow::Borrowed(item.message()),
                    logs: item
                        .logs()
                        .iter()
                        .map(|line| Cow::Borrowed(line.as_str()))
                        .collect(),
                    created_dir: item.created_dir(),
                })
                .collect(),
        }
    }

    /// `None` for a job that cannot be a real one: no ID, or a number of items no request could
    /// have produced. Items are renumbered by position, which the job state machine relies on.
    fn into_domain(self) -> Option<NodeInstallJob> {
        if self.job_id.is_empty() || self.results.is_empty() || self.results.len() > MAX_URLS {
            return None;
        }
        let items = self
            .results
            .into_iter()
            .zip(0..)
            .map(|(item, index)| {
                NodeInstallItem::restore(
                    index,
                    item.url.into_owned(),
                    item.status.into(),
                    item.dependency_method.map(Into::into),
                    item.message.into_owned(),
                    item.logs.into_iter().map(Cow::into_owned).collect(),
                    item.created_dir,
                )
            })
            .collect();
        Some(NodeInstallJob::restore(
            self.job_id.into_owned(),
            self.status.into(),
            self.message.into_owned(),
            self.restarted,
            self.created_at,
            items,
        ))
    }
}

/// The file text for `jobs` (oldest first).
pub(super) fn encode(jobs: &[NodeInstallJob]) -> io::Result<Vec<u8>> {
    let state = State {
        version: VERSION,
        jobs: jobs.iter().map(StoredJob::from_domain).collect(),
    };
    let mut bytes = serde_json::to_vec(&state)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Why a stored file is not used.
#[derive(Debug, PartialEq, Eq)]
enum Rejected {
    /// Written by a newer manager.
    Newer(u64),
    /// Not valid JSON of the expected shape.
    Unreadable,
}

fn decode(bytes: &[u8]) -> Result<Vec<NodeInstallJob>, Rejected> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| Rejected::Unreadable)?;
    match value.get("version").and_then(serde_json::Value::as_u64) {
        Some(VERSION) => {}
        Some(version) if version > VERSION => return Err(Rejected::Newer(version)),
        _ => return Err(Rejected::Unreadable),
    }
    let state: State<'static> = serde_json::from_value(value).map_err(|_| Rejected::Unreadable)?;
    let mut ids = HashSet::new();
    let mut jobs = Vec::new();
    for stored in state.jobs {
        let id = stored.job_id.to_string();
        match stored.into_domain() {
            Some(job) if ids.insert(id) => jobs.push(job),
            _ => tracing::warn!("ignored an invalid or repeated custom-node job in node_jobs.json"),
        }
    }
    Ok(jobs)
}

/// Reads the stored jobs. A missing file is an empty history. A file that is newer or
/// unreadable is moved to `node_jobs.json.bak-<ms>`, so the manager starts empty instead of
/// failing every boot (D-48).
pub(super) fn load(path: &Path) -> io::Result<Vec<NodeInstallJob>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    match decode(&bytes) {
        Ok(jobs) => Ok(jobs),
        Err(rejected) => {
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis());
            fs::rename(
                path,
                path.with_file_name(format!("{FILE_NAME}.bak-{millis}")),
            )?;
            match rejected {
                Rejected::Newer(version) => {
                    tracing::warn!(
                        version,
                        "moved aside custom-node history from a newer manager"
                    );
                }
                Rejected::Unreadable => {
                    tracing::warn!("moved aside an unreadable custom-node history");
                }
            }
            Ok(Vec::new())
        }
    }
}

/// Replaces the file with `bytes`: a temporary file in the same folder is written, synced and
/// renamed over it.
pub(super) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_file_name(format!("{FILE_NAME}.{}.tmp", std::process::id()));
    match fs::remove_file(&temp) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    } else if let Some(parent) = path.parent()
        && sync_directory(parent).is_err()
    {
        tracing::warn!("could not sync the custom-node history directory");
    }
    result
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    fs::File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, urls: &[&str]) -> NodeInstallJob {
        NodeInstallJob::new(
            id,
            1_700_000_000_000,
            urls.iter().map(|url| (*url).to_owned()).collect(),
        )
        .unwrap()
    }

    #[test]
    fn a_running_job_round_trips_with_its_private_folder_flag() {
        let mut running = job(
            "a".repeat(32).as_str(),
            &["https://github.com/o/repo.git", "nope"],
        );
        running.start().unwrap();
        running.item_installing(0).unwrap();
        running.item_mark_created_dir(0).unwrap();
        running.push_log(0, "Cloning").unwrap();
        let bytes = encode(&[
            job("b".repeat(32).as_str(), &["https://github.com/o/x"]),
            running.clone(),
        ])
        .unwrap();

        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.contains(r#""version":1"#));
        assert!(text.contains(r#""created_at":1700000000000"#));
        assert!(text.contains(r#""created_dir":true"#));
        assert!(text.contains(r#""repository":null"#), "{text}");
        assert!(text.contains(r#""dependency_method":null"#));

        let jobs = decode(&bytes).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[1], running);
        assert!(jobs[1].items()[0].created_dir());
        assert_eq!(jobs[1].items()[0].repository(), Some("repo"));
    }

    #[test]
    fn a_finished_job_keeps_its_method_and_messages() {
        let mut done = job("c".repeat(32).as_str(), &["https://github.com/o/repo"]);
        done.start().unwrap();
        done.item_installing(0).unwrap();
        done.item_installed(0, DependencyMethod::RequirementsTxt, &["six".to_owned()])
            .unwrap();
        done.finish(domain::custom_nodes::RestartOutcome::Restarted)
            .unwrap();
        let bytes = encode(std::slice::from_ref(&done)).unwrap();
        assert!(
            String::from_utf8_lossy(&bytes).contains(r#""dependency_method":"requirements.txt""#)
        );
        let restored = decode(&bytes).unwrap().remove(0);
        assert_eq!(restored.status(), NodeJobStatus::Completed);
        assert_eq!(restored.message(), done.message());
        assert!(restored.restarted());
        assert_eq!(
            restored.items()[0].dependency_method(),
            Some(DependencyMethod::RequirementsTxt)
        );
    }

    #[test]
    fn newer_or_unreadable_files_are_rejected() {
        assert_eq!(
            decode(br#"{"version":2,"jobs":[]}"#).unwrap_err(),
            Rejected::Newer(2)
        );
        for text in [
            "",
            "not json",
            "[]",
            r#"{"jobs":[]}"#,
            r#"{"version":1}"#,
            r#"{"version":0,"jobs":[]}"#,
        ] {
            assert_eq!(
                decode(text.as_bytes()).unwrap_err(),
                Rejected::Unreadable,
                "{text}"
            );
        }
    }

    #[test]
    fn impossible_jobs_are_dropped_and_items_are_renumbered() {
        let item = |index: u32| {
            format!(
                r#"{{"index":{index},"url":"https://github.com/o/r","repository":"r","status":"queued","dependency_method":null,"message":"m","logs":[]}}"#
            )
        };
        let job = |id: &str, items: &str| {
            format!(
                r#"{{"job_id":"{id}","status":"queued","message":"m","restarted":false,"created_at":1,"results":[{items}]}}"#
            )
        };
        let text = format!(
            r#"{{"version":1,"jobs":[{},{},{},{}]}}"#,
            job("empty", ""),
            job("", &item(0)),
            job("ok", &format!("{},{}", item(7), item(3))),
            job("ok", &item(0)),
        );
        let jobs = decode(text.as_bytes()).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id(), "ok");
        let indexes: Vec<u32> = jobs[0].items().iter().map(NodeInstallItem::index).collect();
        assert_eq!(indexes, [0, 1]);
    }

    #[test]
    fn load_moves_a_bad_file_aside_and_write_replaces_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_path(dir.path());
        assert!(load(&path).unwrap().is_empty());

        fs::write(&path, "garbage").unwrap();
        assert!(load(&path).unwrap().is_empty());
        assert!(!path.exists());
        let moved: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(moved.len(), 1);
        assert!(moved[0].starts_with("node_jobs.json.bak-"), "{moved:?}");

        let stored = encode(&[job(&"d".repeat(32), &["https://github.com/o/r"])]).unwrap();
        write(&path, &stored).unwrap();
        write(&path, &stored).unwrap();
        assert_eq!(fs::read(&path).unwrap(), stored);
        assert_eq!(load(&path).unwrap().len(), 1);
        let leftovers = fs::read_dir(dir.path())
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
    }
}
