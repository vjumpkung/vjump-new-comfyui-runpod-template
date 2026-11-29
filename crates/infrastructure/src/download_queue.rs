//! PH3 download queue, history and lifecycle hooks.

mod files;
pub(crate) use files::STAGING;
mod storage;
#[cfg(test)]
mod tests;
mod worker;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use application::acquisition::{
    AdapterFailure, ConflictPolicy, Destination, DownloadInput, DownloadMode, DownloadSubmission,
    Downloader, EnqueueDownload, IdentifiedSource, PortFuture, ResolvedDownload, Resolver,
    ResourceItem, RetryDisposition, StopTransfer, TokenReason, Transfer,
};
use domain::{
    acquisition::{
        DownloadFailure, DownloadJob, EngineKind, FailureCode, JobId, JobState, Progress,
        ProviderIdentity, TransitionError,
    },
    shared::SafeName,
};
use sha2::{Digest, Sha256};
use tokio::{
    sync::{Notify, Semaphore, broadcast, mpsc, oneshot, watch},
    time::Instant,
};

use crate::{model_sources::SourceUrl, shared::redact::Redactor};

use self::{
    files::{Target, TargetCheck},
    storage::Store,
    worker::Worker,
};

const HISTORY_LIMIT: usize = 500;
const RESOLUTION_LIMIT: usize = 5;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Queue options supplied by the composition root.
pub struct QueueConfig {
    /// Manager directory containing `downloads.json`.
    pub state_dir: PathBuf,
    /// Maximum number of jobs dispatched concurrently.
    pub concurrency: usize,
    /// Whether interrupted work should start automatically after startup.
    pub autoresume: bool,
}

/// Admission result returned to custom and batch callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnqueueResult {
    /// The source was admitted as a new job.
    Created(DownloadJob),
    /// An existing failed job was requeued.
    Retrying(DownloadJob),
    /// Another active job already owns this provider identity.
    Duplicate(DownloadJob),
    /// An existing file was kept.
    AlreadyDownloaded,
}

/// Queue API error containing public data only.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueueError {
    /// No job with that ID exists.
    #[error("download job not found")]
    NotFound,
    /// An action could not be applied to the current state.
    #[error("invalid download action for the current state")]
    InvalidTransition,
    /// All retained slots are occupied by active jobs.
    #[error("download queue is full")]
    Full,
    /// Shutdown has started.
    #[error("download queue is closed")]
    Closed,
    /// Custom filename needs an explicit conflict policy.
    #[error("a file with this name already exists")]
    NameConflict,
    /// Adapter error made from stable public data.
    #[error("{}", .0.failure)]
    Failed(AdapterFailure),
    /// Admission produced a durable token-required failure.
    #[error("the provider requires a valid token")]
    TokenRequired {
        /// Failed job snapshot.
        job: Box<DownloadJob>,
        /// Missing or rejected token.
        reason: TokenReason,
    },
    /// The queue could not store or clean up its state.
    #[error("download state could not be stored or recovered")]
    Storage,
}

impl From<AdapterFailure> for QueueError {
    fn from(failure: AdapterFailure) -> Self {
        Self::Failed(failure)
    }
}

impl From<TransitionError> for QueueError {
    fn from(_: TransitionError) -> Self {
        Self::InvalidTransition
    }
}

/// Display-safe events sent to the WebSocket presenter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueEvent {
    /// A job was created or changed state.
    Updated(DownloadJob),
    /// Throttled progress for one current transfer.
    Progress {
        /// Job receiving bytes.
        id: JobId,
        /// Current transfer sample.
        progress: Progress,
    },
    /// A terminal job was deleted or pruned.
    Removed(JobId),
    /// Provider authentication needs user attention.
    TokenRequired {
        /// Durable failed job snapshot.
        job: DownloadJob,
        /// Missing or rejected token.
        reason: TokenReason,
    },
}

/// Shared handle to the download queue.
#[derive(Clone)]
pub struct DownloadQueue {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    state: Mutex<State>,
    concurrency: usize,
    resolver: Arc<dyn Resolver>,
    destination: Arc<dyn Destination>,
    downloader: Arc<dyn Downloader>,
    redactor: Arc<Redactor>,
    resolving: Semaphore,
    events: broadcast::Sender<QueueEvent>,
    closing: watch::Sender<bool>,
    finished: Notify,
}

struct State {
    records: Vec<Record>,
    runtime: HashMap<JobId, Runtime>,
    pending: VecDeque<JobId>,
    next_id: u64,
    next_run: u64,
    closed: bool,
    shutdown_error: Option<QueueError>,
}

#[derive(Clone)]
struct Record {
    job: DownloadJob,
    source_key: String,
    resolved_key: Option<String>,
    restartable: bool,
    held: bool,
    resume_partial: bool,
    custom_name: Option<SafeName>,
    mode: DownloadMode,
    on_conflict: Option<ConflictPolicy>,
    target: Option<Target>,
}

#[derive(Default)]
struct Runtime {
    input: Option<IdentifiedSource>,
    prepared: Option<Result<ResolvedDownload, AdapterFailure>>,
    paused: Option<Arc<dyn Transfer>>,
    running: Option<Running>,
    ready_at: Option<Instant>,
    last_progress: Option<Instant>,
    action_lock: Arc<tokio::sync::Mutex<()>>,
}

struct Running {
    sequence: u64,
    commands: mpsc::Sender<Command>,
}

struct Command {
    action: StopTransfer,
    reply: oneshot::Sender<Result<DownloadJob, QueueError>>,
}

#[derive(Clone, Copy)]
enum Action {
    Pause,
    Resume,
    Cancel,
    Retry,
}

impl DownloadQueue {
    /// Opens history, reconciles interrupted jobs and starts eligible workers.
    pub async fn open(
        config: QueueConfig,
        resolver: Arc<dyn Resolver>,
        destination: Arc<dyn Destination>,
        downloader: Arc<dyn Downloader>,
        redactor: Arc<Redactor>,
    ) -> Result<Self, QueueError> {
        if config.concurrency == 0 {
            return Err(QueueError::Storage);
        }
        let (store, records) = tokio::task::spawn_blocking(move || {
            let (store, mut records) =
                Store::open(&config.state_dir).map_err(|_| QueueError::Storage)?;
            let mut changed = false;
            for record in &mut records {
                let old_job = record.job.clone();
                let was_held = record.held;
                recover(record, config.autoresume)?;
                changed |= old_job != record.job || was_held != record.held;
            }
            if changed {
                store.save(&records).map_err(|_| QueueError::Storage)?;
            }
            Ok::<_, QueueError>((store, records))
        })
        .await
        .map_err(|_| QueueError::Storage)??;
        let (events, _) = broadcast::channel(1024);
        let runtime = records
            .iter()
            .map(|record| (record.job.id, Runtime::default()))
            .collect();
        let pending = records
            .iter()
            .filter(|record| record.job.state == JobState::Queued && !record.held)
            .map(|record| record.job.id)
            .collect();
        let next_id = records
            .iter()
            .map(|record| record.job.id.as_u64())
            .max()
            .map_or_else(now_id, |max| now_id().max(max.saturating_add(1)));
        let (closing, _) = watch::channel(false);
        let queue = Self {
            inner: Arc::new(Inner {
                store,
                state: Mutex::new(State {
                    records,
                    runtime,
                    pending,
                    next_id,
                    next_run: 0,
                    closed: false,
                    shutdown_error: None,
                }),
                concurrency: config.concurrency.min(HISTORY_LIMIT),
                resolver,
                destination,
                downloader,
                redactor,
                resolving: Semaphore::new(RESOLUTION_LIMIT),
                events,
                closing,
                finished: Notify::new(),
            }),
        };
        queue.kick();
        Ok(queue)
    }

    /// Admits a custom URL or one already expanded pack or import item.
    pub async fn enqueue(
        &self,
        input: DownloadInput,
        mode: DownloadMode,
    ) -> Result<EnqueueResult, QueueError> {
        self.lock().check_open()?;
        EnqueueDownload::new(self.inner.resolver.as_ref(), self)
            .execute(input, mode)
            .await
    }

    /// Returns newest-created jobs first.
    pub fn list(&self) -> Vec<DownloadJob> {
        self.lock()
            .records
            .iter()
            .rev()
            .map(|record| record.job.clone())
            .collect()
    }

    /// Exports all or selected jobs in legacy resource-list shape.
    pub fn export(&self, ids: Option<&[JobId]>) -> Vec<ResourceItem> {
        self.lock()
            .records
            .iter()
            .rev()
            .filter(|record| ids.is_none_or(|ids| ids.contains(&record.job.id)))
            .map(|record| ResourceItem {
                name: record.job.name.clone(),
                url: record.job.url_redacted.clone(),
                category: record.job.category.clone(),
            })
            .collect()
    }

    /// Subscribes to future job, progress and authentication events.
    pub fn subscribe(&self) -> broadcast::Receiver<QueueEvent> {
        self.inner.events.subscribe()
    }

    /// Pauses a queued or downloading job.
    pub async fn pause(&self, id: JobId) -> Result<DownloadJob, QueueError> {
        self.action(id, Action::Pause).await
    }

    /// Resumes a paused or restart-held job.
    pub async fn resume(&self, id: JobId) -> Result<DownloadJob, QueueError> {
        self.action(id, Action::Resume).await
    }

    /// Cancels a job and removes its staging files.
    pub async fn cancel(&self, id: JobId) -> Result<DownloadJob, QueueError> {
        self.action(id, Action::Cancel).await
    }

    /// Requeues a failed or cancelled job.
    pub async fn retry(&self, id: JobId) -> Result<DownloadJob, QueueError> {
        self.action(id, Action::Retry).await
    }

    /// Deletes one terminal record from history.
    pub async fn delete(&self, id: JobId) -> Result<(), QueueError> {
        let action_lock = self.action_lock(id)?;
        let _guard = action_lock.lock().await;
        let mut state = self.lock();
        state.check_open()?;
        let index = state.index(id)?;
        if !state.records[index].job.state.is_terminal() {
            return Err(QueueError::InvalidTransition);
        }
        if let Some(target) = &state.records[index].target {
            target.clean(id).map_err(|_| QueueError::Storage)?;
        }
        let mut records = state.records.clone();
        records.remove(index);
        self.save(&mut state, records)?;
        state.runtime.remove(&id);
        self.publish(QueueEvent::Removed(id));
        Ok(())
    }

    /// Stops dispatch, waits for workers to stop writing, and leaves their last durable states for recovery.
    pub async fn shutdown(&self) -> Result<(), QueueError> {
        self.lock().closed = true;
        self.inner.closing.send_replace(true);
        loop {
            let finished = self.inner.finished.notified();
            tokio::pin!(finished);
            finished.as_mut().enable();
            {
                let state = self.lock();
                if state
                    .runtime
                    .values()
                    .all(|runtime| runtime.running.is_none())
                {
                    return state.shutdown_error.clone().map_or(Ok(()), Err);
                }
            }
            finished.await;
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn publish(&self, event: QueueEvent) {
        let _ = self.inner.events.send(event);
    }

    fn save(&self, state: &mut State, records: Vec<Record>) -> Result<(), QueueError> {
        self.inner
            .store
            .save(&records)
            .map_err(|_| QueueError::Storage)?;
        state.records = records;
        Ok(())
    }

    fn replace(&self, state: &mut State, record: Record) -> Result<DownloadJob, QueueError> {
        let mut records = state.records.clone();
        let index = state.index(record.job.id)?;
        let job = record.job.clone();
        records[index] = record;
        self.save(state, records)?;
        self.publish(QueueEvent::Updated(job.clone()));
        Ok(job)
    }

    fn action_lock(&self, id: JobId) -> Result<Arc<tokio::sync::Mutex<()>>, QueueError> {
        let state = self.lock();
        state.check_open()?;
        Ok(Arc::clone(
            &state
                .runtime
                .get(&id)
                .ok_or(QueueError::NotFound)?
                .action_lock,
        ))
    }

    async fn resolve(&self, input: &IdentifiedSource) -> Result<ResolvedDownload, AdapterFailure> {
        let _permit = self
            .inner
            .resolving
            .acquire()
            .await
            .map_err(|_| AdapterFailure::permanent(FailureCode::Engine))?;
        self.inner.resolver.resolve(input).await
    }

    async fn check_target(
        &self,
        record: &Record,
        resolved: &ResolvedDownload,
    ) -> Result<TargetCheck, QueueError> {
        let directory = self
            .inner
            .destination
            .directory(&record.job.category)
            .await?;
        let resolved = resolved.clone();
        let custom_name = record.custom_name.clone();
        let check = tokio::task::spawn_blocking(move || {
            TargetCheck::new(&directory, &resolved, custom_name.as_ref())
        })
        .await
        .map_err(|_| QueueError::Storage)??;
        if self.inner.redactor.redact(check.target.name.as_str()) != check.target.name.as_str()
            || self
                .inner
                .redactor
                .redact(&check.target.directory.to_string_lossy())
                != check.target.directory.to_string_lossy()
        {
            return Err(AdapterFailure::permanent(FailureCode::Unsupported).into());
        }
        Ok(check)
    }

    async fn admit(
        &self,
        input: DownloadInput,
        mode: DownloadMode,
        source: IdentifiedSource,
    ) -> Result<EnqueueResult, QueueError> {
        let custom_name = if mode == DownloadMode::Custom {
            input
                .name
                .as_ref()
                .map(|name| {
                    if self.inner.redactor.redact(name) != name.as_str() {
                        return Err(AdapterFailure::permanent(FailureCode::Unsupported).into());
                    }
                    SafeName::new(name).map_err(|_| {
                        QueueError::from(AdapterFailure::permanent(FailureCode::Unsupported))
                    })
                })
                .transpose()?
        } else {
            None
        };
        let source_key = fingerprint(&source.identity);
        {
            let state = self.lock();
            state.check_open()?;
            if let Some(job) = state.duplicate(&source_key, None, None) {
                return Ok(EnqueueResult::Duplicate(job));
            }
            if state.records.len() >= HISTORY_LIMIT
                && state
                    .records
                    .iter()
                    .all(|record| !record.job.state.is_terminal())
            {
                return Err(QueueError::Full);
            }
        }
        let (url_redacted, restartable) = redact_url(&self.inner.redactor, source.source.url());
        let now = now_ms();
        let mut record = Record {
            job: DownloadJob {
                id: JobId::new(0),
                name: input
                    .name
                    .as_deref()
                    .map(|name| self.inner.redactor.redact(name).into_owned())
                    .unwrap_or_else(|| url_redacted.clone()),
                url_redacted,
                category: input.category,
                provider: source.source.provider(),
                engine: source.source.provider().default_engine(),
                state: JobState::Queued,
                failure: None,
                file_name: None,
                dest_rel: None,
                progress: Progress::default(),
                verified: None,
                created_ms: now,
                updated_ms: now,
                attempts: 0,
            },
            source_key,
            resolved_key: None,
            restartable,
            held: false,
            resume_partial: false,
            custom_name,
            mode,
            on_conflict: input.on_conflict,
            target: None,
        };
        let resolved = self.resolve(&source).await;
        let check = match &resolved {
            Ok(resolved) => {
                record.resolved_key = Some(fingerprint(&resolved.identity));
                record.job.engine = resolved.source.engine();
                Some(self.check_target(&record, resolved).await?)
            }
            Err(failure)
                if failure.token_reason.is_some() || failure.retry != RetryDisposition::Never =>
            {
                None
            }
            Err(failure) => return Err((*failure).into()),
        };
        let token = resolved
            .as_ref()
            .err()
            .and_then(|failure| failure.token_reason);
        let outcome = self.commit_admission(record, source, resolved, check, token)?;
        self.kick();
        Ok(outcome)
    }

    fn commit_admission(
        &self,
        mut record: Record,
        source: IdentifiedSource,
        resolved: Result<ResolvedDownload, AdapterFailure>,
        check: Option<TargetCheck>,
        token: Option<TokenReason>,
    ) -> Result<EnqueueResult, QueueError> {
        let mut state = self.lock();
        state.check_open()?;
        if let Some(job) = state.duplicate(&record.source_key, record.resolved_key.as_deref(), None)
        {
            return Ok(EnqueueResult::Duplicate(job));
        }
        let existing = state.records.iter().rposition(|old| {
            old.job.state == JobState::Failed
                && old.job.category == record.job.category
                && old.custom_name == record.custom_name
                && old.job.failure.is_some_and(|failure| {
                    matches!(
                        failure.code,
                        FailureCode::TokenRequired | FailureCode::CancelledByRestart
                    )
                })
                && old.matches(&record.source_key, record.resolved_key.as_deref())
        });
        if let Some(check) = check {
            let Some(target) = check.choose(record.mode, record.on_conflict, |path| {
                state.reserved(path, None)
            })?
            else {
                return Ok(EnqueueResult::AlreadyDownloaded);
            };
            if record.job.name == record.job.url_redacted {
                record.job.name = target.name.to_string();
            }
            record.set_target(target);
        }
        if let Some(index) = existing {
            record.job.id = state.records[index].job.id;
            record.job.created_ms = state.records[index].job.created_ms;
        } else {
            record.job.id = JobId::new(state.next_id);
            state.next_id = state.next_id.checked_add(1).ok_or(QueueError::Full)?;
        }
        if let (Some(_), Err(failure)) = (token, &resolved) {
            record.job.transition(JobState::Resolving, now_ms())?;
            record.job.fail(failure.failure, now_ms())?;
        }
        let id = record.job.id;
        let job = record.job.clone();
        let mut records = state.records.clone();
        let removed = if let Some(index) = existing {
            records[index] = record;
            None
        } else {
            let removed = if records.len() < HISTORY_LIMIT {
                None
            } else {
                let index = records
                    .iter()
                    .position(|record| record.job.state.is_terminal())
                    .ok_or(QueueError::Full)?;
                let removed = records.remove(index);
                if let Some(target) = removed.target {
                    target
                        .clean(removed.job.id)
                        .map_err(|_| QueueError::Storage)?;
                }
                Some(removed.job.id)
            };
            records.push(record);
            removed
        };
        self.save(&mut state, records)?;
        if let Some(removed) = removed {
            state.runtime.remove(&removed);
            self.publish(QueueEvent::Removed(removed));
        }
        let runtime = state.runtime.entry(id).or_default();
        runtime.input = Some(source);
        runtime.prepared = token.is_none().then_some(resolved);
        runtime.ready_at = None;
        self.publish(QueueEvent::Updated(job.clone()));
        if let Some(reason) = token {
            self.publish(QueueEvent::TokenRequired {
                job: job.clone(),
                reason,
            });
            return Err(QueueError::TokenRequired {
                job: Box::new(job),
                reason,
            });
        }
        state.pending.push_back(id);
        Ok(if existing.is_some() {
            EnqueueResult::Retrying(job)
        } else {
            EnqueueResult::Created(job)
        })
    }

    fn kick(&self) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        let running = state
            .runtime
            .values()
            .filter(|runtime| runtime.running.is_some())
            .count();
        for _ in running..self.inner.concurrency {
            let now = Instant::now();
            let Some(index) = state.pending.iter().position(|id| {
                state.runtime.get(id).is_some_and(|runtime| {
                    runtime.running.is_none() && runtime.ready_at.is_none_or(|at| at <= now)
                })
            }) else {
                break;
            };
            let id = state.pending[index];
            let Ok(mut record) = state.record(id).cloned() else {
                state.pending.remove(index);
                continue;
            };
            if record.job.state != JobState::Queued || record.held {
                state.pending.remove(index);
                continue;
            }
            if record
                .job
                .transition(JobState::Resolving, now_ms())
                .is_err()
                || self.replace(&mut state, record).is_err()
            {
                tracing::warn!("could not persist download dispatch");
                break;
            }
            state.pending.remove(index);
            let (commands, receiver) = mpsc::channel(1);
            state.next_run += 1;
            let sequence = state.next_run;
            let runtime = state.runtime.entry(id).or_default();
            runtime.running = Some(Running { sequence, commands });
            runtime.last_progress = None;
            runtime.ready_at = None;
            let queue = self.clone();
            tokio::spawn(
                Worker {
                    queue,
                    id,
                    sequence,
                    commands: receiver,
                }
                .run(),
            );
        }
    }

    async fn action(&self, id: JobId, action: Action) -> Result<DownloadJob, QueueError> {
        let queue = self.clone();
        tokio::spawn(async move {
            let action_lock = queue.action_lock(id)?;
            let _guard = action_lock.lock().await;
            queue.perform_action(id, action).await
        })
        .await
        .map_err(|_| QueueError::Storage)?
    }

    async fn perform_action(&self, id: JobId, action: Action) -> Result<DownloadJob, QueueError> {
        loop {
            let (paused, reply) = {
                let mut state = self.lock();
                state.check_open()?;
                let record = state.record(id)?;
                match (action, record.job.state) {
                    (Action::Pause, JobState::Downloading)
                    | (Action::Cancel, JobState::Resolving | JobState::Downloading) => {
                        let running = state
                            .runtime
                            .get(&id)
                            .and_then(|runtime| runtime.running.as_ref())
                            .ok_or(QueueError::InvalidTransition)?;
                        let (reply, receiver) = oneshot::channel();
                        let command = Command {
                            action: if matches!(action, Action::Pause) {
                                StopTransfer::Pause
                            } else {
                                StopTransfer::Cancel
                            },
                            reply,
                        };
                        running
                            .commands
                            .try_send(command)
                            .map_err(|_| QueueError::InvalidTransition)?;
                        (None, Some(receiver))
                    }
                    (Action::Cancel, JobState::Paused | JobState::Queued) => {
                        let paused = state
                            .runtime
                            .get(&id)
                            .and_then(|runtime| runtime.paused.clone());
                        if paused.is_none() {
                            return self.apply_idle_action(&mut state, id, action);
                        }
                        (paused, None)
                    }
                    _ => {
                        let result = self.apply_idle_action(&mut state, id, action);
                        drop(state);
                        self.kick();
                        return result;
                    }
                }
            };
            if let Some(paused) = paused {
                paused.stop(StopTransfer::Cancel).await?;
                let mut state = self.lock();
                return self.apply_idle_action(&mut state, id, action);
            }
            if let Some(reply) = reply
                && let Ok(result) = reply.await
            {
                return result;
            }
            // The transfer may have finished while the action was waiting to be read.
        }
    }

    fn apply_idle_action(
        &self,
        state: &mut State,
        id: JobId,
        action: Action,
    ) -> Result<DownloadJob, QueueError> {
        let mut record = state.record(id)?.clone();
        let runtime = state.runtime.get(&id).ok_or(QueueError::NotFound)?;
        match (action, record.job.state) {
            (Action::Pause, JobState::Queued) => {
                record.job.transition(JobState::Paused, now_ms())?
            }
            (Action::Resume, JobState::Paused) => {
                record.job.transition(JobState::Queued, now_ms())?
            }
            (Action::Resume, JobState::Queued) if record.held => record.job.updated_ms = now_ms(),
            (Action::Cancel, JobState::Queued | JobState::Paused) => {
                record.job.transition(JobState::Cancelled, now_ms())?
            }
            (Action::Retry, JobState::Failed | JobState::Cancelled) => {
                if state
                    .duplicate(&record.source_key, record.resolved_key.as_deref(), Some(id))
                    .is_some()
                {
                    return Err(QueueError::InvalidTransition);
                }
                if !record.restartable && runtime.input.is_none() {
                    return Err(AdapterFailure::permanent(FailureCode::CancelledByRestart).into());
                }
                record.job.transition(JobState::Queued, now_ms())?;
                record.job.attempts = 0;
                record.job.progress = Progress::default();
                record.job.verified = None;
                record.resume_partial = false;
            }
            _ => return Err(QueueError::InvalidTransition),
        }
        record.held = false;
        let target = record.target.clone();
        let job = self.replace(state, record)?;
        state.pending.retain(|queued| *queued != id);
        let runtime = state.runtime.entry(id).or_default();
        runtime.ready_at = None;
        if matches!(action, Action::Retry | Action::Cancel) {
            runtime.prepared = None;
            runtime.paused = None;
        }
        if job.state == JobState::Queued {
            state.pending.push_back(id);
        } else if job.state == JobState::Cancelled
            && let Some(target) = target
        {
            target.clean(id).map_err(|_| QueueError::Storage)?;
        }
        Ok(job)
    }
}

impl DownloadSubmission for DownloadQueue {
    type Outcome = EnqueueResult;
    type Error = QueueError;

    fn submit(
        &self,
        input: DownloadInput,
        mode: DownloadMode,
        source: IdentifiedSource,
    ) -> PortFuture<'_, Result<Self::Outcome, Self::Error>> {
        Box::pin(self.admit(input, mode, source))
    }
}

impl State {
    fn check_open(&self) -> Result<(), QueueError> {
        if self.closed {
            Err(QueueError::Closed)
        } else {
            Ok(())
        }
    }

    fn index(&self, id: JobId) -> Result<usize, QueueError> {
        self.records
            .iter()
            .position(|record| record.job.id == id)
            .ok_or(QueueError::NotFound)
    }

    fn record(&self, id: JobId) -> Result<&Record, QueueError> {
        Ok(&self.records[self.index(id)?])
    }

    fn duplicate(
        &self,
        source: &str,
        resolved: Option<&str>,
        except: Option<JobId>,
    ) -> Option<DownloadJob> {
        self.records
            .iter()
            .find(|record| {
                !record.job.state.is_terminal()
                    && Some(record.job.id) != except
                    && record.matches(source, resolved)
            })
            .map(|record| record.job.clone())
    }

    fn reserved(&self, path: &std::path::Path, except: Option<JobId>) -> bool {
        self.records.iter().any(|record| {
            !record.job.state.is_terminal()
                && Some(record.job.id) != except
                && record
                    .target
                    .as_ref()
                    .is_some_and(|target| target.final_path() == path)
        })
    }
}

impl Record {
    fn matches(&self, source: &str, resolved: Option<&str>) -> bool {
        self.source_key == source
            || self
                .resolved_key
                .as_deref()
                .zip(resolved)
                .is_some_and(|(a, b)| a == b)
    }

    fn set_target(&mut self, target: Target) {
        self.job.progress.bytes_total = target.expected_size;
        self.job.file_name = Some(target.name.clone());
        self.job.dest_rel = Some(format!("{}/{}", self.job.category, target.name));
        self.target = Some(target);
    }
}

fn fingerprint(identity: &ProviderIdentity) -> String {
    let mut hash = Sha256::new();
    hash.update([identity.provider as u8]);
    hash.update(identity.key.as_bytes());
    format!("{:x}", hash.finalize())
}

fn redact_url(redactor: &Redactor, original: &str) -> (String, bool) {
    let Ok(source) = SourceUrl::parse(original) else {
        return ("[REDACTED]".into(), false);
    };
    let public = source.public_url();
    let decoded = percent_encoding::percent_decode_str(public).decode_utf8_lossy();
    if redactor.redact(public) != public || redactor.redact(&decoded) != decoded.as_ref() {
        return ("[REDACTED]".into(), false);
    }
    (public.to_owned(), source.persistent_url().is_some())
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

fn now_id() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros(),
    )
    .unwrap_or(u64::MAX)
}

fn recover(record: &mut Record, autoresume: bool) -> Result<(), QueueError> {
    let now = now_ms();
    let previous = record.job.state;
    if previous == JobState::Verifying {
        let result = record
            .target
            .as_ref()
            .ok_or(QueueError::Storage)?
            .finish(record.job.id);
        match result {
            Ok(verified) => {
                record.job.verified = Some(verified);
                record.job.transition(JobState::Completed, now)?;
            }
            Err(failure) => record.job.fail(failure.failure, now)?,
        }
    } else {
        record.job.recover_interrupted(now);
        if previous == JobState::Downloading {
            record.resume_partial = record.job.engine == EngineKind::Aria2;
            if !record.resume_partial {
                record.job.progress.bytes_done = 0;
                if let Some(target) = &record.target {
                    target
                        .clean(record.job.id)
                        .map_err(|_| QueueError::Storage)?;
                }
            } else if autoresume {
                record.job.transition(JobState::Queued, now)?;
            }
        }
        if record.job.state == JobState::Queued && (!autoresume || record.held) {
            record.held = true;
        }
        if !record.restartable && !record.job.state.is_terminal() {
            if record.job.state == JobState::Paused {
                record.job.transition(JobState::Queued, now)?;
            }
            record.job.transition(JobState::Resolving, now)?;
            record
                .job
                .fail(DownloadFailure::new(FailureCode::CancelledByRestart), now)?;
        }
    }
    if record.job.state.is_terminal()
        && let Some(target) = &record.target
        && target.clean(record.job.id).is_err()
    {
        tracing::warn!("could not remove recovered download staging");
    }
    Ok(())
}
