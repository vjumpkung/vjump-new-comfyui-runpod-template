use super::*;
use application::acquisition::{TransferRequest, retry_delay};
use domain::acquisition::Verified;

pub(super) struct Worker {
    pub(super) queue: DownloadQueue,
    pub(super) id: JobId,
    pub(super) sequence: u64,
    pub(super) commands: mpsc::Receiver<Command>,
}

enum End {
    Handled,
    Failed(AdapterFailure),
    Shutdown,
}

impl Worker {
    pub(super) async fn run(mut self) {
        let mut closing = self.queue.inner.closing.subscribe();
        let result = self.transfer(&mut closing).await;
        if let Err(error) = self.finish_run(result) {
            tracing::error!(job_id = %self.id, %error, "could not persist download result");
        }
        {
            let mut state = self.queue.lock();
            if let Some(runtime) = state.runtime.get_mut(&self.id)
                && runtime
                    .running
                    .as_ref()
                    .is_some_and(|run| run.sequence == self.sequence)
            {
                runtime.running = None;
            }
            self.queue.inner.finished.notify_waiters();
        }
        self.queue.kick();
    }

    async fn transfer(&mut self, closing: &mut watch::Receiver<bool>) -> Result<End, QueueError> {
        let (record, source, prepared) = {
            let mut state = self.queue.lock();
            let record = state.record(self.id)?.clone();
            let runtime = state
                .runtime
                .get_mut(&self.id)
                .ok_or(QueueError::NotFound)?;
            (record, runtime.input.clone(), runtime.prepared.take())
        };
        let resolved = if let Some(prepared) = prepared {
            prepared
        } else {
            let input = match source {
                Some(source) => source,
                None => self
                    .queue
                    .inner
                    .resolver
                    .identify(&record.job.url_redacted)?,
            };
            tokio::select! {
                biased;
                () = wait_until_closed(closing) => return Ok(End::Shutdown),
                Some(command) = self.commands.recv() => return self.stop(command, None).await,
                result = self.queue.resolve(&input) => result,
            }
        };
        let resolved = match resolved {
            Ok(resolved) => resolved,
            Err(failure) => return Ok(End::Failed(failure)),
        };
        let Some(target) = self.target(record, &resolved).await? else {
            return Ok(End::Handled);
        };
        let resume = self.queue.lock().record(self.id)?.resume_partial;
        let preparation = target.clone();
        let id = self.id;
        tokio::task::spawn_blocking(move || preparation.prepare_staging(id, resume))
            .await
            .map_err(|_| QueueError::Storage)??;
        if *closing.borrow() {
            return Ok(End::Shutdown);
        }
        if let Ok(command) = self.commands.try_recv() {
            return self.stop(command, None).await;
        }
        let state = Arc::downgrade(&self.queue.inner);
        let sequence = self.sequence;
        let transfer = self
            .queue
            .inner
            .downloader
            .start(TransferRequest {
                job_id: self.id,
                staging_dir: target.staging_dir(self.id),
                output_path: target.output_path(self.id),
                resume,
                source: resolved.source,
                report_progress: Arc::new(move |sample| {
                    if let Some(inner) = state.upgrade() {
                        report(&DownloadQueue { inner }, id, sequence, sample);
                    }
                }),
            })
            .await?;
        let started = self.mark_downloading(transfer.engine());
        if started.is_err() {
            transfer.stop(StopTransfer::Pause).await?;
            started?;
        }
        loop {
            tokio::select! {
                biased;
                () = wait_until_closed(closing) => {
                    transfer.stop(StopTransfer::Pause).await?;
                    return Ok(End::Shutdown);
                }
                Some(command) = self.commands.recv() => {
                    let end = self.stop(command, Some(&transfer)).await?;
                    if !matches!(end, End::Failed(_)) {
                        return Ok(end);
                    }
                }
                result = transfer.wait() => {
                    return match result {
                        Ok(_) => self.verify(target).await,
                        Err(failure) => Ok(End::Failed(failure)),
                    };
                }
            }
        }
    }

    async fn target(
        &self,
        record: Record,
        resolved: &ResolvedDownload,
    ) -> Result<Option<Target>, QueueError> {
        if let Some(target) = record.target {
            return Ok(Some(target));
        }
        let check = self.queue.check_target(&record, resolved).await?;
        let mut state = self.queue.lock();
        let mut record = state.record(self.id)?.clone();
        let key = fingerprint(&resolved.identity);
        if state
            .duplicate(&record.source_key, Some(&key), Some(self.id))
            .is_some()
        {
            record.job.transition(JobState::Cancelled, now_ms())?;
            self.queue.replace(&mut state, record)?;
            return Ok(None);
        }
        let target = check.choose(record.mode, record.on_conflict, |path| {
            state.reserved(path, Some(self.id))
        })?;
        if let Some(target) = &target {
            if record.job.name == record.job.url_redacted {
                record.job.name = target.name.as_str().to_owned();
            }
            record.set_target(target.clone());
            record.resolved_key = Some(key);
        } else {
            record.job.transition(JobState::Cancelled, now_ms())?;
        }
        self.queue.replace(&mut state, record)?;
        Ok(target)
    }

    fn mark_downloading(&self, engine: EngineKind) -> Result<(), QueueError> {
        let mut state = self.queue.lock();
        let mut record = state.record(self.id)?.clone();
        record.job.engine = engine;
        record.job.transition(JobState::Downloading, now_ms())?;
        self.queue.replace(&mut state, record)?;
        state
            .runtime
            .get_mut(&self.id)
            .ok_or(QueueError::NotFound)?
            .paused = None;
        Ok(())
    }

    async fn stop(
        &self,
        command: Command,
        active: Option<&Arc<dyn Transfer>>,
    ) -> Result<End, QueueError> {
        let paused = self
            .queue
            .lock()
            .runtime
            .get(&self.id)
            .and_then(|runtime| runtime.paused.clone());
        let handle = active.or(paused.as_ref());
        if let Some(transfer) = handle
            && let Err(failure) = transfer.stop(command.action).await
        {
            let _ = command.reply.send(Err(failure.into()));
            return Ok(End::Failed(failure));
        }
        let result = self.mark_stopped(command.action, handle.cloned());
        let stop = result.as_ref().map(|_| ()).map_err(Clone::clone);
        let _ = command.reply.send(result);
        stop?;
        Ok(End::Handled)
    }

    fn mark_stopped(
        &self,
        action: StopTransfer,
        active: Option<Arc<dyn Transfer>>,
    ) -> Result<DownloadJob, QueueError> {
        let mut state = self.queue.lock();
        let mut record = state.record(self.id)?.clone();
        let can_resume = action == StopTransfer::Pause && record.job.engine == EngineKind::Aria2;
        record.resume_partial = can_resume;
        if !can_resume {
            record.job.progress.bytes_done = 0;
            record.job.progress.speed_bps = None;
            record.job.progress.eta_s = None;
            if let Some(target) = &record.target {
                target.clean(self.id).map_err(|_| QueueError::Storage)?;
            }
        }
        let next = match action {
            StopTransfer::Pause => JobState::Paused,
            StopTransfer::Cancel => JobState::Cancelled,
        };
        record.job.transition(next, now_ms())?;
        let job = self.queue.replace(&mut state, record)?;
        state
            .runtime
            .get_mut(&self.id)
            .ok_or(QueueError::NotFound)?
            .paused = if can_resume { active } else { None };
        Ok(job)
    }

    async fn verify(&self, mut target: Target) -> Result<End, QueueError> {
        let id = self.id;
        let staged = target.clone();
        let size = tokio::task::spawn_blocking(move || staged.staged_size(id))
            .await
            .map_err(|_| QueueError::Storage)??;
        target.staged_size = Some(size);
        {
            let mut state = self.queue.lock();
            let mut record = state.record(id)?.clone();
            record.job.transition(JobState::Verifying, now_ms())?;
            record.job.progress.bytes_done = size;
            record.job.progress.speed_bps = None;
            record.job.progress.eta_s = None;
            record.target = Some(target.clone());
            self.queue.replace(&mut state, record)?;
        }
        let staged = target.clone();
        let verified = tokio::task::spawn_blocking(move || staged.finish(id))
            .await
            .map_err(|_| QueueError::Storage)??;
        self.mark_completed(verified)?;
        if target.clean(id).is_err() {
            tracing::warn!(job_id = %id, "could not remove completed download staging");
        }
        Ok(End::Handled)
    }

    fn mark_completed(&self, verified: Verified) -> Result<(), QueueError> {
        let mut state = self.queue.lock();
        let mut record = state.record(self.id)?.clone();
        record.job.verified = Some(verified);
        record.job.transition(JobState::Completed, now_ms())?;
        self.queue.replace(&mut state, record)?;
        Ok(())
    }

    fn finish_run(&self, result: Result<End, QueueError>) -> Result<(), QueueError> {
        let mut state = self.queue.lock();
        let failure = match result {
            Ok(End::Handled | End::Shutdown) => return Ok(()),
            Ok(End::Failed(failure)) | Err(QueueError::Failed(failure)) => failure,
            Err(error) => {
                if state.closed {
                    state.shutdown_error = Some(error.clone());
                }
                AdapterFailure::permanent(FailureCode::Engine)
            }
        };
        let mut record = state.record(self.id)?.clone();
        if !matches!(
            record.job.state,
            JobState::Resolving | JobState::Downloading | JobState::Verifying
        ) {
            return Ok(());
        }
        let delay = (!state.closed)
            .then(|| retry_delay(record.job.attempts, failure.retry))
            .flatten();
        record.resume_partial = delay.is_some()
            && record.job.engine == EngineKind::Aria2
            && record.job.state == JobState::Downloading;
        if !record.resume_partial
            && let Some(target) = &record.target
            && target.clean(self.id).is_err()
        {
            tracing::warn!(job_id = %self.id, "could not remove failed download staging");
        }
        if let Some(delay) = delay {
            record.job.requeue_attempt(now_ms())?;
            self.queue.replace(&mut state, record)?;
            let at = Instant::now() + delay;
            state
                .runtime
                .get_mut(&self.id)
                .ok_or(QueueError::NotFound)?
                .ready_at = Some(at);
            state.pending.push_back(self.id);
            let queue = Arc::downgrade(&self.queue.inner);
            tokio::spawn(async move {
                tokio::time::sleep_until(at).await;
                if let Some(inner) = queue.upgrade() {
                    DownloadQueue { inner }.kick();
                }
            });
        } else {
            record.job.fail(failure.failure, now_ms())?;
            let job = self.queue.replace(&mut state, record)?;
            if let Some(reason) = failure.token_reason {
                self.queue
                    .publish(QueueEvent::TokenRequired { job, reason });
            }
        }
        Ok(())
    }
}

async fn wait_until_closed(closing: &mut watch::Receiver<bool>) {
    let _ = closing.wait_for(|closed| *closed).await;
}

fn report(queue: &DownloadQueue, id: JobId, sequence: u64, mut sample: Progress) {
    let mut state = queue.lock();
    let Ok(index) = state.index(id) else { return };
    if state.records[index].job.state != JobState::Downloading {
        return;
    }
    let Some(runtime) = state.runtime.get_mut(&id) else {
        return;
    };
    if runtime
        .running
        .as_ref()
        .is_none_or(|run| run.sequence != sequence)
    {
        return;
    }
    let now = Instant::now();
    let publish = runtime
        .last_progress
        .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL);
    if publish {
        runtime.last_progress = Some(now);
    }
    let record = &mut state.records[index];
    sample.bytes_total = sample.bytes_total.or(record.job.progress.bytes_total);
    record.job.progress = sample;
    if publish {
        queue.publish(QueueEvent::Progress {
            id,
            progress: sample,
        });
    }
}
