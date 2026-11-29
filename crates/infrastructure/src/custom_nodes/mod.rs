//! Custom-node install jobs: the persistent queue, its single worker and the real tools
//! (FR-BE-NODE-1 to FR-BE-NODE-7).
//!
//! [`NodeJobs`] keeps every job in memory behind one mutex and mirrors it to
//! `STATE_DIR/node_jobs.json` after each saved step. One worker runs the oldest queued job under
//! the ComfyUI maintenance gate. Everything that leaves this module is redacted (NFR-SEC-1).

mod process;
mod store;
#[cfg(test)]
pub(crate) mod tests;
mod tools;

use std::{
    collections::{HashMap, hash_map::Entry},
    io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use application::{
    acquisition::PortFuture,
    custom_nodes::{MaintenanceGate, MaintenanceSession, NodeJobStore, NodeWorkspace, RunNodeJob},
};
use domain::{
    comfy_runtime::RuntimeState,
    custom_nodes::{
        DependencyMethod, MAX_JOBS, MAX_URLS, NodeInstallItem, NodeInstallJob, NodeItemStatus,
        NodeJobStatus, RepoUrl, prune_jobs,
    },
};
use tokio::{
    sync::{Notify, broadcast},
    task::JoinHandle,
};

use crate::{
    comfy_runtime::{ComfyRuntime, MaintenancePermit},
    config::Config,
    shared::redact::Redactor,
};

pub use tools::{InstalledNode, InstalledNodes, NodeAction, NodeActionError, ProcessNodeTools};

/// Where the installer works and which tools it runs. Built from the existing runtime and
/// download settings; there are no environment variables of its own.
#[derive(Debug, Clone)]
pub struct NodesConfig {
    /// `<COMFYUI_PATH>/custom_nodes`.
    pub custom_nodes_dir: PathBuf,
    /// `STATE_DIR`, which holds `node_jobs.json`.
    pub state_dir: PathBuf,
    /// The `git` program.
    pub git: PathBuf,
    /// The ComfyUI Python, which runs `install.py`. Its virtual environment is the one `uv`
    /// installs into.
    pub python: PathBuf,
    /// The `uv` program.
    pub uv: PathBuf,
}

impl NodesConfig {
    /// The container defaults on top of the manager configuration.
    pub fn from_config(config: &Config) -> Self {
        Self {
            custom_nodes_dir: config.runtime.comfy_path.join("custom_nodes"),
            state_dir: config.downloads.state_dir.clone(),
            git: PathBuf::from("git"),
            python: PathBuf::from("/opt/venv/bin/python"),
            uv: PathBuf::from("uv"),
        }
    }
}

/// One URL that a submission rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    /// `urls` for the list itself, `urls[3]` for one entry.
    pub field: String,
    /// What is wrong, in English.
    pub message: String,
}

/// Why a submission was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitError {
    /// Another job is queued or running (v1 only).
    Busy,
    /// The list or some of its URLs break the rules.
    Invalid(Vec<FieldError>),
    /// The job could not be created.
    Internal,
}

/// A change to a job, for the WebSocket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeEvent {
    /// The job changed.
    Job {
        /// Job ID.
        job_id: String,
        /// Current state.
        status: NodeJobStatus,
        /// Status text.
        message: String,
        /// Whether ComfyUI was restarted.
        restarted: bool,
    },
    /// An item changed.
    Item {
        /// Job ID.
        job_id: String,
        /// Position in the job.
        index: u32,
        /// Submitted URL.
        url: String,
        /// Repository folder, or `None` for an invalid URL.
        repository: Option<String>,
        /// Current state.
        status: NodeItemStatus,
        /// How dependencies were handled, once known.
        dependency_method: Option<DependencyMethod>,
        /// Status text.
        message: String,
    },
    /// An item wrote a redacted output line.
    Log {
        /// Job ID.
        job_id: String,
        /// Position in the job.
        index: u32,
        /// The line.
        line: String,
    },
}

/// The custom-node job service. Clones share one queue.
#[derive(Clone)]
pub struct NodeJobs(Arc<Inner>);

struct Inner {
    /// Every job, oldest first. Never held across an await.
    jobs: Mutex<Vec<NodeInstallJob>>,
    /// Orders file writes the way the snapshots were taken.
    write: Arc<tokio::sync::Mutex<()>>,
    path: PathBuf,
    events: broadcast::Sender<NodeEvent>,
    wake: Notify,
    redactor: Arc<Redactor>,
    workspace: Arc<dyn NodeWorkspace>,
    gate: Arc<dyn MaintenanceGate>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl NodeJobs {
    /// Loads the stored jobs, repairs what a crash left behind, and starts the worker.
    ///
    /// A job stored as `running` becomes `failed` ("interrupted by manager restart"), and
    /// the folder of every item that job created and never finished is removed (FR-BE-NODE-7).
    /// Queued jobs run again.
    pub async fn open(
        config: NodesConfig,
        workspace: Arc<dyn NodeWorkspace>,
        gate: Arc<dyn MaintenanceGate>,
        redactor: Arc<Redactor>,
    ) -> io::Result<Self> {
        tokio::fs::create_dir_all(&config.custom_nodes_dir).await?;
        tokio::fs::create_dir_all(&config.state_dir).await?;
        let path = store::file_path(&config.state_dir);
        let load_path = path.clone();
        let mut jobs = tokio::task::spawn_blocking(move || store::load(&load_path))
            .await
            .map_err(io::Error::other)??;

        let mut changed = false;
        for job in &mut jobs {
            let was_running = job.status() == NodeJobStatus::Running;
            for (index, repo) in job.recover_interrupted() {
                let line = match workspace.remove(&repo).await {
                    Ok(()) => {
                        // Recovery never runs for this item again, but keep the record true.
                        let _ = job.item_clear_created_dir(index);
                        format!("Removed the incomplete folder {repo}.")
                    }
                    Err(error) => {
                        tracing::warn!(repo, "could not remove an incomplete custom node folder");
                        format!(
                            "Could not remove the incomplete folder {repo}: {}",
                            error.message
                        )
                    }
                };
                let _ = job.push_log(index, redactor.redact(&line).into_owned());
            }
            changed |= was_running;
        }
        let stored = jobs.len();
        prune_jobs(&mut jobs, MAX_JOBS);
        changed |= jobs.len() != stored;

        let (events, _) = broadcast::channel(1024);
        let inner = Arc::new(Inner {
            jobs: Mutex::new(jobs),
            write: Arc::new(tokio::sync::Mutex::new(())),
            path,
            events,
            wake: Notify::new(),
            redactor,
            workspace,
            gate,
            worker: Mutex::new(None),
        });
        if changed {
            inner.persist().await;
        }
        let worker = tokio::spawn(run_worker(Arc::clone(&inner)));
        *inner.worker.lock().unwrap_or_else(PoisonError::into_inner) = Some(worker);
        Ok(Self(inner))
    }

    /// v1 admission (D-47): 1 to 100 valid, distinct URLs, and no other job queued or running.
    pub async fn submit_v1(&self, urls: Vec<String>) -> Result<NodeInstallJob, SubmitError> {
        let urls: Vec<String> = urls.iter().map(|url| url.trim().to_owned()).collect();
        validate_urls(&urls)?;
        self.0.insert(urls, true).await
    }

    /// LEG-2 admission (D-47): only the number of URLs is checked, and the job always queues.
    /// A URL that breaks a rule fails its item when the job reaches it.
    pub async fn submit_legacy(&self, urls: Vec<String>) -> Result<NodeInstallJob, SubmitError> {
        check_count(&urls)?;
        self.0.insert(urls, false).await
    }

    /// Every job, newest first.
    pub fn list(&self) -> Vec<NodeInstallJob> {
        self.0.lock_jobs().iter().rev().cloned().collect()
    }

    /// One job by ID.
    pub fn get(&self, id: &str) -> Option<NodeInstallJob> {
        self.0
            .lock_jobs()
            .iter()
            .find(|job| job.id() == id)
            .cloned()
    }

    /// A receiver of job, item and log events.
    pub fn subscribe(&self) -> broadcast::Receiver<NodeEvent> {
        self.0.events.subscribe()
    }

    /// Stops the worker and stores the last state. A running job stays `running` on disk and
    /// is repaired at the next start; its tool processes die with their futures.
    pub async fn shutdown(&self) {
        let worker = self
            .0
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(worker) = worker {
            worker.abort();
            let _ = worker.await;
            self.0.persist().await;
        }
    }
}

impl Inner {
    fn lock_jobs(&self) -> MutexGuard<'_, Vec<NodeInstallJob>> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A copy of `job` with every secret removed from its text.
    fn redacted(&self, job: &NodeInstallJob) -> NodeInstallJob {
        let clean = |text: &str| self.redactor.redact(text).into_owned();
        let items = job
            .items()
            .iter()
            .map(|item| {
                NodeInstallItem::restore(
                    item.index(),
                    clean(item.url()),
                    item.status(),
                    item.dependency_method(),
                    clean(item.message()),
                    item.logs().iter().map(|line| clean(line)).collect(),
                    item.created_dir(),
                )
            })
            .collect();
        NodeInstallJob::restore(
            job.id().to_owned(),
            job.status(),
            clean(job.message()),
            job.restarted(),
            job.created_at_ms(),
            items,
        )
    }

    /// Writes every job to disk. Failures are logged: the jobs stay available in memory.
    async fn persist(&self) {
        // The guard moves into the blocking task, so a write that was started always finishes
        // before the next one begins, even when this future is dropped.
        let ordered = Arc::clone(&self.write).lock_owned().await;
        let encoded = store::encode(&self.lock_jobs());
        let result = match encoded {
            Ok(bytes) => {
                let path = self.path.clone();
                tokio::task::spawn_blocking(move || {
                    let _ordered = ordered;
                    store::write(&path, &bytes)
                })
                .await
                .unwrap_or_else(|error| Err(io::Error::other(error)))
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            tracing::warn!(%error, "could not store the custom-node jobs");
        }
    }

    /// Adds a queued job. With `exclusive`, another queued or running job refuses it.
    async fn insert(
        &self,
        urls: Vec<String>,
        exclusive: bool,
    ) -> Result<NodeInstallJob, SubmitError> {
        let id = random_id().map_err(|_| SubmitError::Internal)?;
        let job = NodeInstallJob::new(id, now_ms(), urls).map_err(|_| SubmitError::Internal)?;
        let stored = self.redacted(&job);
        {
            let mut jobs = self.lock_jobs();
            if exclusive && jobs.iter().any(|existing| !existing.is_finished()) {
                return Err(SubmitError::Busy);
            }
            jobs.push(stored.clone());
            prune_jobs(&mut jobs, MAX_JOBS);
        }
        self.persist().await;
        let _ = self.events.send(job_event(&stored));
        self.wake.notify_one();
        Ok(stored)
    }

    fn next_queued(&self) -> Option<NodeInstallJob> {
        self.lock_jobs()
            .iter()
            .find(|job| job.status() == NodeJobStatus::Queued)
            .cloned()
    }
}

impl NodeJobStore for Inner {
    fn save<'a>(&'a self, job: &'a NodeInstallJob, changed: &'a [u32]) -> PortFuture<'a, ()> {
        Box::pin(async move {
            let stored = self.redacted(job);
            let mut events: Vec<NodeEvent> = changed
                .iter()
                .filter_map(|&index| item_event(&stored, index))
                .collect();
            events.push(job_event(&stored));
            {
                let mut jobs = self.lock_jobs();
                if let Some(slot) = jobs.iter_mut().find(|slot| slot.id() == stored.id()) {
                    *slot = stored;
                }
            }
            self.persist().await;
            for event in events {
                let _ = self.events.send(event);
            }
        })
    }

    fn log(&self, job_id: &str, index: u32, line: &str) {
        let line = self.redactor.redact(line).into_owned();
        if let Some(job) = self.lock_jobs().iter_mut().find(|job| job.id() == job_id) {
            let _ = job.push_log(index, line.clone());
        }
        let _ = self.events.send(NodeEvent::Log {
            job_id: job_id.to_owned(),
            index,
            line,
        });
    }
}

fn job_event(job: &NodeInstallJob) -> NodeEvent {
    NodeEvent::Job {
        job_id: job.id().to_owned(),
        status: job.status(),
        message: job.message().to_owned(),
        restarted: job.restarted(),
    }
}

fn item_event(job: &NodeInstallJob, index: u32) -> Option<NodeEvent> {
    let item = job.items().get(usize::try_from(index).ok()?)?;
    Some(NodeEvent::Item {
        job_id: job.id().to_owned(),
        index,
        url: item.url().to_owned(),
        repository: item.repository().map(str::to_owned),
        status: item.status(),
        dependency_method: item.dependency_method(),
        message: item.message().to_owned(),
    })
}

/// Runs queued jobs one at a time, oldest first, for as long as the service lives.
async fn run_worker(inner: Arc<Inner>) {
    loop {
        let Some(job) = inner.next_queued() else {
            inner.wake.notified().await;
            continue;
        };
        RunNodeJob::new(&*inner.workspace, &*inner, &*inner.gate)
            .execute(job)
            .await;
    }
}

fn check_count(urls: &[String]) -> Result<(), SubmitError> {
    let message = if urls.is_empty() {
        "Provide at least one custom node URL."
    } else if urls.len() > MAX_URLS {
        "Provide at most 100 custom node URLs."
    } else {
        return Ok(());
    };
    Err(SubmitError::Invalid(vec![FieldError {
        field: "urls".to_owned(),
        message: message.to_owned(),
    }]))
}

/// v1 rules: the count, every URL valid, and no URL twice (after trimming).
fn validate_urls(urls: &[String]) -> Result<(), SubmitError> {
    check_count(urls)?;
    let mut errors = Vec::new();
    let mut first_seen: HashMap<&str, usize> = HashMap::new();
    for (index, url) in urls.iter().enumerate() {
        let message = match RepoUrl::parse(url) {
            Err(error) => error.to_string(),
            Ok(_) => match first_seen.entry(url.as_str()) {
                Entry::Occupied(first) => format!("Duplicate of urls[{}].", first.get()),
                Entry::Vacant(slot) => {
                    slot.insert(index);
                    continue;
                }
            },
        };
        errors.push(FieldError {
            field: format!("urls[{index}]"),
            message,
        });
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(SubmitError::Invalid(errors))
    }
}

/// 32 lowercase hexadecimal characters.
fn random_id() -> io::Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The ComfyUI maintenance gate as the job's gate: a job holds it from its first step to its
/// last, and may restart ComfyUI under it.
#[derive(Clone)]
pub struct ComfyMaintenance {
    runtime: ComfyRuntime,
}

impl ComfyMaintenance {
    /// Uses the gate of `runtime`.
    pub fn new(runtime: ComfyRuntime) -> Self {
        Self { runtime }
    }
}

impl MaintenanceGate for ComfyMaintenance {
    fn acquire(&self) -> PortFuture<'_, Box<dyn MaintenanceSession>> {
        Box::pin(async move {
            let permit = self.runtime.maintenance().await;
            Box::new(ComfySession {
                permit,
                runtime: self.runtime.clone(),
            }) as Box<dyn MaintenanceSession>
        })
    }
}

struct ComfySession {
    permit: MaintenancePermit,
    runtime: ComfyRuntime,
}

impl MaintenanceSession for ComfySession {
    fn is_running(&self) -> bool {
        self.runtime.snapshot().state == RuntimeState::Running
    }

    fn restart(self: Box<Self>) -> PortFuture<'static, Result<(), String>> {
        Box::pin(async move {
            let status = self
                .permit
                .restart_to_launch()
                .await
                .map_err(|error| error.to_string())?;
            if status.state == RuntimeState::Starting && status.pid.is_some() {
                Ok(())
            } else {
                Err("Could not restart ComfyUI. Check its runtime status.".to_owned())
            }
        })
    }
}
