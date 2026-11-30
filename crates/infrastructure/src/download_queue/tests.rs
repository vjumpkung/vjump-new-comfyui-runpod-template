use super::*;
use application::acquisition::TransferRequest;
use domain::acquisition::{Category, ExpectedHash, Provider, SourceRef, Verified};
use tokio::sync::Semaphore;

struct Fixture {
    path: tempfile::TempDir,
    queue: DownloadQueue,
    releases: Arc<Semaphore>,
    starts: mpsc::UnboundedReceiver<(JobId, bool)>,
}

impl Fixture {
    async fn new() -> Self {
        let path = tempfile::tempdir().unwrap();
        let releases = Arc::new(Semaphore::new(0));
        let (starts, receiver) = mpsc::unbounded_channel();
        let queue = DownloadQueue::open(
            QueueConfig {
                state_dir: path.path().join("state"),
                concurrency: 1,
                autoresume: true,
            },
            Arc::new(FixtureResolver),
            Arc::new(FixtureDestination(path.path().join("models"))),
            Arc::new(FixtureDownloader {
                releases: Arc::clone(&releases),
                starts,
            }),
            Arc::new(Redactor::default()),
        )
        .await
        .unwrap();
        Self {
            path,
            queue,
            releases,
            starts: receiver,
        }
    }

    async fn create(&self, url: &str, name: Option<&str>) -> DownloadJob {
        let created = self
            .queue
            .enqueue(input(url, name, None), DownloadMode::Custom)
            .await
            .unwrap();
        let EnqueueResult::Created(job) = created else {
            panic!("expected a new job")
        };
        job
    }

    async fn next_start(&mut self, id: JobId, resuming: bool) {
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), self.starts.recv())
                .await
                .unwrap(),
            Some((id, resuming))
        );
    }

    async fn state(&self, id: JobId, wanted: JobState) -> DownloadJob {
        let mut events = self.queue.subscribe();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(job) = self
                    .queue
                    .list()
                    .into_iter()
                    .find(|job| job.id == id && job.state == wanted)
                {
                    return job;
                }
                events.recv().await.unwrap();
            }
        })
        .await
        .unwrap_or_else(|_| panic!("job {id} did not reach {wanted:?}: {:?}", self.queue.list()))
    }
}

struct FixtureResolver;

impl Resolver for FixtureResolver {
    fn identify(&self, url: &str) -> Result<IdentifiedSource, AdapterFailure> {
        let source = SourceUrl::parse(url)
            .map_err(|_| AdapterFailure::permanent(FailureCode::Unsupported))?;
        Ok(IdentifiedSource {
            source: SourceRef::Direct(url.to_owned()),
            identity: source.identity().clone(),
        })
    }

    fn resolve<'a>(
        &'a self,
        input: &'a IdentifiedSource,
    ) -> PortFuture<'a, Result<ResolvedDownload, AdapterFailure>> {
        Box::pin(async move {
            let url = input.source.url();
            let parsed = reqwest::Url::parse(url).unwrap();
            let basename = parsed.path_segments().unwrap().next_back().unwrap();
            Ok(ResolvedDownload {
                identity: input.identity.clone(),
                file_name: SafeName::new(basename).unwrap(),
                expected_size: Some(if basename == "disk.bin" { u64::MAX } else { 3 }),
                expected_hash: if basename == "hash.bin" {
                    Some(ExpectedHash::new("0".repeat(64)).unwrap())
                } else {
                    None
                },
                source: application::acquisition::TransferSource::Aria2 {
                    url: url.to_owned(),
                    hf_bearer: None,
                    signed: false,
                },
            })
        })
    }
}

struct FixtureDestination(PathBuf);

impl Destination for FixtureDestination {
    fn directory<'a>(&'a self, _: &'a Category) -> PortFuture<'a, Result<PathBuf, AdapterFailure>> {
        Box::pin(async { Ok(self.0.clone()) })
    }
}

struct FixtureDownloader {
    releases: Arc<Semaphore>,
    starts: mpsc::UnboundedSender<(JobId, bool)>,
}

impl Downloader for FixtureDownloader {
    fn start(
        &self,
        request: TransferRequest,
    ) -> PortFuture<'_, Result<Arc<dyn Transfer>, AdapterFailure>> {
        Box::pin(async move {
            self.starts.send((request.job_id, request.resume)).unwrap();
            let transfer = FixtureTransfer {
                request,
                releases: Arc::clone(&self.releases),
            };
            Ok(Arc::new(transfer) as Arc<dyn Transfer>)
        })
    }
}

struct FixtureTransfer {
    request: TransferRequest,
    releases: Arc<Semaphore>,
}

impl Transfer for FixtureTransfer {
    fn engine(&self) -> EngineKind {
        EngineKind::Aria2
    }

    fn wait(&self) -> PortFuture<'_, Result<EngineKind, AdapterFailure>> {
        Box::pin(async {
            (self.request.report_progress)(Progress {
                bytes_done: 1,
                bytes_total: Some(3),
                ..Progress::default()
            });
            self.releases.acquire().await.unwrap().forget();
            tokio::fs::write(&self.request.output_path, b"abc")
                .await
                .unwrap();
            Ok(self.engine())
        })
    }

    fn stop(&self, _: StopTransfer) -> PortFuture<'_, Result<(), AdapterFailure>> {
        Box::pin(async { Ok(()) })
    }
}

fn input(url: &str, name: Option<&str>, on_conflict: Option<ConflictPolicy>) -> DownloadInput {
    DownloadInput {
        url: url.into(),
        name: name.map(str::to_owned),
        category: Category::new("loras").unwrap(),
        on_conflict,
    }
}

#[tokio::test]
async fn fifo_progress_pause_resume_cancel_and_retry() {
    let mut fixture = Fixture::new().await;
    let mut events = fixture.queue.subscribe();
    let url = "https://fixture.invalid/first.bin";
    let first = fixture.create(url, None).await;
    fixture.next_start(first.id, false).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let QueueEvent::Progress { id, progress } = events.recv().await.unwrap() {
                assert_eq!(id, first.id);
                assert_eq!(progress.bytes_done, 1);
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(
        matches!(fixture.queue.enqueue(input(url, None, None), DownloadMode::Custom).await, Ok(EnqueueResult::Duplicate(job)) if job.id == first.id)
    );

    let second = fixture
        .create("https://fixture.invalid/second.bin", None)
        .await;
    assert_eq!(
        fixture.queue.pause(second.id).await.unwrap().state,
        JobState::Paused
    );
    assert_eq!(
        fixture.queue.pause(first.id).await.unwrap().state,
        JobState::Paused
    );
    fixture.queue.resume(first.id).await.unwrap();
    fixture.next_start(first.id, true).await;
    fixture.queue.resume(second.id).await.unwrap();
    fixture.queue.cancel(first.id).await.unwrap();
    fixture.next_start(second.id, false).await;
    fixture.releases.add_permits(1);
    assert_eq!(
        fixture.state(second.id, JobState::Completed).await.verified,
        Some(Verified::Size)
    );
    assert!(!fixture.path.path().join("models/first.bin").exists());

    fixture.queue.retry(first.id).await.unwrap();
    fixture.next_start(first.id, false).await;
    fixture.releases.add_permits(1);
    fixture.state(first.id, JobState::Completed).await;
    assert_eq!(
        std::fs::read(fixture.path.path().join("models/first.bin")).unwrap(),
        b"abc"
    );
    fixture.queue.shutdown().await.unwrap();
}

#[tokio::test]
async fn conflicts_integrity_and_disk_space_are_checked_before_publication() {
    let mut fixture = Fixture::new().await;
    let path = fixture.path.path().join("models");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("chosen.bin"), b"old").unwrap();
    let url = "https://fixture.invalid/input.bin";
    assert_eq!(
        fixture
            .queue
            .enqueue(input(url, Some("chosen"), None), DownloadMode::Custom)
            .await,
        Err(QueueError::NameConflict)
    );
    std::fs::write(path.join("chosen.v2.bin"), b"old").unwrap();
    for name in ["chosen.v2", "chosen.bin", "chosen.BIN"] {
        assert_eq!(
            fixture
                .queue
                .enqueue(input(url, Some(name), None), DownloadMode::Custom)
                .await,
            Err(QueueError::NameConflict),
            "{name}"
        );
    }
    let Ok(EnqueueResult::Created(numbered)) = fixture
        .queue
        .enqueue(
            input(url, Some("chosen.bin"), Some(ConflictPolicy::KeepBoth)),
            DownloadMode::Custom,
        )
        .await
    else {
        panic!("expected numbered destination")
    };
    fixture.next_start(numbered.id, false).await;
    fixture.releases.add_permits(1);
    fixture.state(numbered.id, JobState::Completed).await;
    assert_eq!(std::fs::read(path.join("chosen.bin")).unwrap(), b"old");
    assert_eq!(std::fs::read(path.join("chosen (1).bin")).unwrap(), b"abc");

    let corrupt = fixture
        .create("https://fixture.invalid/hash.bin", None)
        .await;
    fixture.next_start(corrupt.id, false).await;
    fixture.releases.add_permits(1);
    assert_eq!(
        fixture
            .state(corrupt.id, JobState::Failed)
            .await
            .failure
            .unwrap()
            .code,
        FailureCode::Integrity
    );
    assert!(!path.join("hash.bin").exists());
    let disk = fixture
        .create("https://fixture.invalid/disk.bin", None)
        .await;
    let failure = fixture
        .state(disk.id, JobState::Failed)
        .await
        .failure
        .unwrap();
    assert_eq!(failure.code, FailureCode::DiskFull);
    assert_eq!(failure.needed_bytes, Some(u64::MAX));
    assert!(!path.join("disk.bin").exists());
    fixture.queue.shutdown().await.unwrap();
}

#[tokio::test]
async fn opaque_sources_never_enter_the_journal_and_need_resubmission_after_restart() {
    let mut fixture = Fixture::new().await;
    let job = fixture
        .create(
            "https://fixture.invalid/model.bin?id=fixture_private_canary",
            None,
        )
        .await;
    fixture.next_start(job.id, false).await;
    fixture.state(job.id, JobState::Downloading).await;
    fixture.queue.shutdown().await.unwrap();
    let state_dir = fixture.path.path().join("state");
    let stored = std::fs::read_to_string(state_dir.join("downloads.json")).unwrap();
    assert!(!stored.contains("fixture_private_canary"));
    assert!(!stored.contains("?id="));
    let reopened = DownloadQueue::open(
        QueueConfig {
            state_dir,
            concurrency: 1,
            autoresume: true,
        },
        Arc::new(FixtureResolver),
        Arc::new(FixtureDestination(fixture.path.path().join("models"))),
        Arc::clone(&fixture.queue.inner.downloader),
        Arc::new(Redactor::default()),
    )
    .await
    .unwrap();
    let failed = &reopened.list()[0];
    assert_eq!(failed.id, job.id);
    assert_eq!(
        failed.failure.unwrap().code,
        FailureCode::CancelledByRestart
    );
    assert_eq!(failed.url_redacted, "https://fixture.invalid/model.bin");
    assert_eq!(
        SourceUrl::parse(&failed.url_redacted).unwrap().provider(),
        Provider::Direct
    );
    reopened.shutdown().await.unwrap();
}
