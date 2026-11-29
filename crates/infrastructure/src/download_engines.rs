//! Manager-owned transfer engines (FR-BE-DL-3, FR-BE-DL-6/7/8).

mod aria2;
mod hf_relay;
mod process;

#[cfg(all(test, unix))]
mod tests;

use std::{
    collections::HashMap,
    fmt::Write,
    io,
    path::PathBuf,
    sync::{Arc, Weak},
    time::Duration,
};

use application::acquisition::{
    AdapterFailure, Downloader, PortFuture, StopTransfer, TokenReason, Transfer, TransferRequest,
    TransferSource,
};
use domain::acquisition::{EngineKind, FailureCode, JobId, Progress};
use reqwest::{Client, Url, redirect::Policy};
use tokio::{
    process::Command,
    sync::Mutex,
    time::{Instant, sleep},
};

use self::{
    aria2::{Aria2, RpcError},
    hf_relay::Relay,
    process::{HfDownload, HfStartError, Process},
};
use crate::shared::redact::Redactor;

const POLL: Duration = Duration::from_millis(250);
const ARIA2_PORT: u16 = 6800;
const DRIVE_DRIVER: &str = "/opt/vjump-manager/scripts/gdown_driver.py";
type Report = Arc<dyn Fn(Progress) + Send + Sync>;
type PausedJobs = Mutex<HashMap<JobId, Arc<AriaTransfer>>>;

/// The transfer engine's HTTP clients could not be initialized.
#[derive(Debug, thiserror::Error)]
#[error("could not initialize the managed download engines")]
pub struct EngineStartupError;

/// Adapter for the queue's transfer port.
pub struct ManagedDownloader {
    aria2: Arc<Aria2>,
    hf_http: Client,
    hf_program: PathBuf,
    python: PathBuf,
    drive_driver: PathBuf,
    paused: Arc<PausedJobs>,
    redactor: Arc<Redactor>,
}

impl ManagedDownloader {
    /// Returns the current aria2 global transfer cap in bytes per second. Zero is unlimited.
    pub async fn bandwidth_limit(&self) -> u64 {
        self.aria2.bandwidth_limit().await
    }

    /// Applies a new cap to the managed aria2 daemon for this manager session.
    pub async fn set_bandwidth_limit(
        &self,
        bytes_per_second: u64,
    ) -> Result<(), EngineStartupError> {
        self.aria2
            .set_bandwidth_limit(bytes_per_second)
            .await
            .map_err(|_| EngineStartupError)
    }
    /// Initializes the engines. The first aria2 transfer starts its loopback daemon.
    pub fn start(concurrency: usize, redactor: Arc<Redactor>) -> Result<Self, EngineStartupError> {
        Self::start_with(
            concurrency,
            "aria2c".into(),
            ARIA2_PORT,
            "hf".into(),
            "python3".into(),
            DRIVE_DRIVER.into(),
            redactor,
        )
    }

    fn start_with(
        concurrency: usize,
        aria2_program: PathBuf,
        port: u16,
        hf_program: PathBuf,
        python: PathBuf,
        drive_driver: PathBuf,
        redactor: Arc<Redactor>,
    ) -> Result<Self, EngineStartupError> {
        let hf_http = Client::builder()
            .redirect(Policy::none())
            .referer(false)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| EngineStartupError)?;
        let aria2 = Arc::new(Aria2::new(concurrency, aria2_program, port)?);
        Ok(Self {
            aria2,
            hf_http,
            hf_program,
            python,
            drive_driver,
            paused: Arc::default(),
            redactor,
        })
    }

    /// Stops aria2 after the queue has persisted its in-flight job states.
    pub async fn shutdown(&self) {
        self.paused.lock().await.clear();
        self.aria2.shutdown().await;
    }

    async fn start_transfer(
        &self,
        request: TransferRequest,
    ) -> Result<Arc<dyn Transfer>, AdapterFailure> {
        let paused = self.paused.lock().await.remove(&request.job_id);
        if let Some(transfer) = paused {
            if request.resume {
                if let Err(error) = transfer.resume(request.report_progress).await {
                    self.paused.lock().await.insert(request.job_id, transfer);
                    return Err(error);
                }
                return Ok(transfer);
            }
            transfer.stop(StopTransfer::Cancel).await?;
        }
        match &request.source {
            TransferSource::Aria2 {
                url,
                hf_bearer,
                signed,
            } => {
                self.aria(
                    &request,
                    url,
                    hf_bearer.as_deref(),
                    *signed,
                    hf_bearer.is_some(),
                )
                .await
            }
            TransferSource::HuggingFace {
                repo,
                revision,
                path,
                repo_type,
                url,
                token,
            } => {
                let source = HfDownload {
                    repo,
                    path,
                    revision,
                    repo_type: repo_type.as_deref(),
                    token: token.as_deref(),
                };
                match Process::hf(
                    &self.hf_program,
                    &request.staging_dir,
                    request.output_path.clone(),
                    source,
                )
                .await
                {
                    Ok(process) => Ok(ProcessTransfer::new(
                        process,
                        EngineKind::Hf,
                        request.report_progress,
                    )),
                    Err(HfStartError::Launch) => {
                        self.aria(&request, url, token.as_deref(), false, true)
                            .await
                    }
                    Err(HfStartError::Setup(error)) => Err(error),
                }
            }
            TransferSource::GoogleDrive { url } => {
                let process =
                    Process::drive(&self.python, &self.drive_driver, &request.output_path, url)
                        .await?;
                Ok(ProcessTransfer::new(
                    process,
                    EngineKind::Gdown,
                    request.report_progress,
                ))
            }
        }
    }

    async fn aria(
        &self,
        request: &TransferRequest,
        url: &str,
        bearer: Option<&str>,
        signed: bool,
        hf: bool,
    ) -> Result<Arc<dyn Transfer>, AdapterFailure> {
        let url =
            Url::parse(url).map_err(|_| AdapterFailure::permanent(FailureCode::Unsupported))?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(AdapterFailure::permanent(FailureCode::Unsupported));
        }
        let (url, relay, header) = if let Some(bearer) = bearer.filter(|value| !value.is_empty()) {
            let token = bearer.strip_prefix("Bearer ").unwrap_or(bearer);
            let value = format!("Bearer {token}");
            reqwest::header::HeaderValue::from_str(&value)
                .map_err(|_| AdapterFailure::token_required(TokenReason::Rejected))?;
            let relay = Relay::start(self.hf_http.clone(), url, Arc::clone(&self.redactor))
                .await
                .map_err(|error| io_failure(&error))?;
            (
                relay.url.clone(),
                Some(relay),
                Some(format!("Authorization: {value}")),
            )
        } else {
            (url.to_string(), None, None)
        };
        let job = aria2::Job::start(
            self.aria2.clone(),
            url,
            &request.output_path,
            relay.is_some(),
            header,
        )
        .await
        .map_err(rpc_failure)?;
        Ok(Arc::new(AriaTransfer {
            id: request.job_id,
            signed,
            auth: if hf {
                Some(if bearer.is_some() {
                    TokenReason::Rejected
                } else {
                    TokenReason::Missing
                })
            } else {
                None
            },
            paused: Arc::downgrade(&self.paused),
            state: Arc::new(Mutex::new(AriaRun {
                job,
                relay,
                mode: Mode::Running,
                report: request.report_progress.clone(),
            })),
        }))
    }
}

impl Downloader for ManagedDownloader {
    fn start(
        &self,
        request: TransferRequest,
    ) -> PortFuture<'_, Result<Arc<dyn Transfer>, AdapterFailure>> {
        Box::pin(self.start_transfer(request))
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Running,
    Paused,
    Stopped,
    Finished(Result<EngineKind, AdapterFailure>),
}

#[derive(Clone)]
struct AriaTransfer {
    id: JobId,
    signed: bool,
    auth: Option<TokenReason>,
    paused: Weak<PausedJobs>,
    state: Arc<Mutex<AriaRun>>,
}

struct AriaRun {
    job: aria2::Job,
    relay: Option<Relay>,
    mode: Mode,
    report: Report,
}

impl AriaTransfer {
    async fn resume(&self, report: Report) -> Result<(), AdapterFailure> {
        let mut state = self.state.lock().await;
        state.job.resume().await.map_err(rpc_failure)?;
        state.report = report;
        state.mode = Mode::Running;
        Ok(())
    }

    async fn wait_running(&self) -> Result<EngineKind, AdapterFailure> {
        let mut unresponsive = 0;
        loop {
            {
                let mut state = self.state.lock().await;
                match state.mode {
                    Mode::Running => {
                        let status = state.job.status().await;
                        let outcome = match status {
                            Ok(status) => {
                                unresponsive = 0;
                                let done =
                                    parse_count(status.completed_length.as_deref()).unwrap_or(0);
                                let total = parse_count(status.total_length.as_deref())
                                    .filter(|total| *total > 0);
                                let speed = parse_count(status.download_speed.as_deref());
                                (state.report)(progress(done, total, speed, false));
                                match status.status.as_str() {
                                    "complete" => Some(Ok(EngineKind::Aria2)),
                                    "error" => {
                                        Some(Err(aria_failure(&status, self.signed, self.auth)))
                                    }
                                    "removed" => Some(Err(engine_failure())),
                                    _ => None,
                                }
                            }
                            Err(RpcError::Unavailable) if unresponsive < 2 => {
                                unresponsive += 1;
                                None
                            }
                            Err(error) => Some(Err(rpc_failure(error))),
                        };
                        if let Some(outcome) = outcome {
                            state.mode = Mode::Finished(outcome);
                            state.job.forget().await;
                            state.relay = None;
                            return outcome;
                        }
                    }
                    Mode::Finished(outcome) => return outcome,
                    Mode::Stopped => return Err(engine_failure()),
                    Mode::Paused => {}
                }
            }
            sleep(POLL).await;
        }
    }

    async fn stop_running(&self, action: StopTransfer) -> Result<(), AdapterFailure> {
        let mut state = self.state.lock().await;
        match (action, state.mode) {
            (StopTransfer::Pause, Mode::Running) => {
                state
                    .job
                    .control("aria2.forcePause", "paused")
                    .await
                    .map_err(rpc_failure)?;
                state.mode = Mode::Paused;
                if let Some(paused) = self.paused.upgrade() {
                    paused.lock().await.insert(self.id, Arc::new(self.clone()));
                }
            }
            (StopTransfer::Cancel, Mode::Running | Mode::Paused) => {
                state
                    .job
                    .control("aria2.forceRemove", "removed")
                    .await
                    .map_err(rpc_failure)?;
                state.job.forget().await;
                state.mode = Mode::Stopped;
                state.relay = None;
                if let Some(paused) = self.paused.upgrade() {
                    paused.lock().await.remove(&self.id);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Transfer for AriaTransfer {
    fn engine(&self) -> EngineKind {
        EngineKind::Aria2
    }

    fn wait(&self) -> PortFuture<'_, Result<EngineKind, AdapterFailure>> {
        Box::pin(self.wait_running())
    }

    fn stop(&self, action: StopTransfer) -> PortFuture<'_, Result<(), AdapterFailure>> {
        Box::pin(self.stop_running(action))
    }
}

struct ProcessTransfer {
    state: Mutex<ProcessRun>,
    engine: EngineKind,
    report: Report,
}

struct ProcessRun {
    process: Process,
    mode: Mode,
}

impl ProcessTransfer {
    fn new(process: Process, engine: EngineKind, report: Report) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ProcessRun {
                process,
                mode: Mode::Running,
            }),
            engine,
            report,
        })
    }

    async fn wait_running(&self) -> Result<EngineKind, AdapterFailure> {
        let mut previous = (Instant::now(), 0u64);
        loop {
            {
                let mut state = self.state.lock().await;
                match state.mode {
                    Mode::Running => {
                        let (done, total) = state.process.progress().await;
                        let now = Instant::now();
                        let elapsed_ms = u64::try_from(now.duration_since(previous.0).as_millis())
                            .unwrap_or(u64::MAX);
                        let speed = done
                            .saturating_sub(previous.1)
                            .saturating_mul(1000)
                            .checked_div(elapsed_ms);
                        previous = (now, done);
                        (self.report)(progress(done, total, speed, self.engine == EngineKind::Hf));
                        let outcome = match state.process.check().await {
                            Ok(false) => None,
                            Ok(true) => Some(Ok(self.engine)),
                            Err(error) => Some(Err(error)),
                        };
                        if let Some(outcome) = outcome {
                            state.mode = Mode::Finished(outcome);
                            return outcome;
                        }
                    }
                    Mode::Finished(outcome) => return outcome,
                    Mode::Stopped | Mode::Paused => return Err(engine_failure()),
                }
            }
            sleep(POLL).await;
        }
    }
}

impl Transfer for ProcessTransfer {
    fn engine(&self) -> EngineKind {
        self.engine
    }

    fn wait(&self) -> PortFuture<'_, Result<EngineKind, AdapterFailure>> {
        Box::pin(self.wait_running())
    }

    fn stop(&self, _: StopTransfer) -> PortFuture<'_, Result<(), AdapterFailure>> {
        Box::pin(async {
            let mut state = self.state.lock().await;
            if matches!(state.mode, Mode::Running) {
                state.process.stop().await?;
                state.mode = Mode::Stopped;
            }
            Ok(())
        })
    }
}

fn progress(done: u64, total: Option<u64>, speed: Option<u64>, estimated: bool) -> Progress {
    let eta_s = total
        .zip(speed)
        .and_then(|(total, speed)| total.saturating_sub(done).checked_div(speed));
    Progress {
        bytes_done: done,
        bytes_total: total,
        speed_bps: speed,
        eta_s,
        estimated,
    }
}

fn parse_count(s: Option<&str>) -> Option<u64> {
    s?.parse().ok()
}

fn aria_failure(status: &aria2::Status, signed: bool, auth: Option<TokenReason>) -> AdapterFailure {
    let message = status.error_message.as_deref().unwrap_or_default();
    let http = message
        .split_once("status=")
        .and_then(|(_, tail)| tail.get(..3))
        .and_then(|code| code.parse::<u16>().ok());
    match http {
        Some(403 | 410) if signed => return AdapterFailure::expired(),
        Some(401 | 403) => {
            return if let Some(reason) = auth {
                AdapterFailure::token_required(reason)
            } else {
                AdapterFailure::permanent(FailureCode::Forbidden)
            };
        }
        Some(404 | 410) => return AdapterFailure::permanent(FailureCode::NotFound),
        Some(400..=499) => return AdapterFailure::permanent(FailureCode::Forbidden),
        Some(500..=599) => return AdapterFailure::network(),
        _ => {}
    }
    match status.error_code.as_deref() {
        Some("2" | "5" | "6" | "7" | "19" | "29") => AdapterFailure::network(),
        Some("3" | "4") => AdapterFailure::permanent(FailureCode::NotFound),
        Some("9") => AdapterFailure::permanent(FailureCode::DiskFull),
        Some("24") => auth.map_or_else(
            || AdapterFailure::permanent(FailureCode::Forbidden),
            AdapterFailure::token_required,
        ),
        Some("32") => AdapterFailure::permanent(FailureCode::Integrity),
        _ => engine_failure(),
    }
}

fn engine_failure() -> AdapterFailure {
    AdapterFailure::permanent(FailureCode::Engine)
}

fn rpc_failure(error: RpcError) -> AdapterFailure {
    match error {
        RpcError::Unavailable => AdapterFailure::network(),
        RpcError::Refused => engine_failure(),
    }
}

fn io_failure(error: &io::Error) -> AdapterFailure {
    if error.kind() == io::ErrorKind::StorageFull {
        AdapterFailure::permanent(FailureCode::DiskFull)
    } else {
        engine_failure()
    }
}

fn random_hex<const N: usize>() -> io::Result<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let mut hex = String::with_capacity(N * 2);
    for byte in bytes {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(hex)
}

fn scrub_command(command: &mut Command) {
    for name in [
        "HF_TOKEN",
        "HUGGINGFACE_TOKEN",
        "HUGGING_FACE_HUB_TOKEN",
        "CIVITAI_TOKEN",
        "MANAGER_AUTH_TOKEN",
        "JUPYTER_TOKEN",
        "HUGGINGFACE_HUB_TOKEN",
        "PRE_DOWNLOAD_MODEL_URL",
    ] {
        command.env_remove(name);
    }
}
