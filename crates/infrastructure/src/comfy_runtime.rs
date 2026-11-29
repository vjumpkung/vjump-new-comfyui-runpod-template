//! ComfyUI supervisor. Construct after taking the manager's instance lock and keep
//! the handle for the lifetime of the server. Dropping it leaves ComfyUI and its PID file intact.

#[cfg(target_os = "linux")]
mod process;
#[cfg(not(target_os = "linux"))]
#[path = "comfy_runtime/unsupported.rs"]
mod process;

#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, RwLock, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use application::comfy_runtime::{
    ActionError, ProcessState, RuntimeAction, RuntimeIo, RuntimeIoError, RuntimeTime, Supervisor,
};
use domain::comfy_runtime::{ProcessIdentity, RuntimeState, RuntimeStatus};
use tokio::{
    net::TcpStream,
    sync::{Mutex, OwnedMutexGuard},
    task::JoinHandle,
    time::{self, Instant, MissedTickBehavior},
};

use self::process::Process;

const PID_FILE: &str = "/tmp/python_process.pid";
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
const READY_INTERVAL: Duration = Duration::from_secs(1);
const MONITOR_INTERVAL: Duration = Duration::from_secs(5);

/// Launch and readiness settings supplied by the server's configuration.
pub struct RuntimeSettings {
    /// ComfyUI working directory (`COMFYUI_PATH`).
    pub cwd: PathBuf,
    /// Legacy `CMD` words, expanded by Bash from its environment.
    pub command: String,
    /// Combined boot and process output (`PROGRAM_LOG`).
    pub program_log: PathBuf,
    /// Loopback port to probe (8188 in the container).
    pub port: u16,
    /// Time to wait for HTTP 200 from `/system_stats`.
    pub ready_timeout: Duration,
    /// Whether to restart after an unexpected exit.
    pub autorestart: bool,
}

/// Shared runtime handle for the HTTP controllers and event composition.
#[derive(Clone)]
pub struct ComfyRuntime(Arc<Inner>);

type Snapshot = Arc<RwLock<Option<RuntimeStatus>>>;
type StatusCallback = Box<dyn Fn(&RuntimeStatus) + Send + Sync>;

struct Inner {
    supervisor: Arc<Mutex<Supervisor<RuntimeAdapter>>>,
    gate: Arc<Mutex<()>>,
    latest: Snapshot,
}

impl ComfyRuntime {
    /// Adopt a live PID-file identity or check for an external listener, then start monitoring.
    /// Receives the last redacted lines and reports each snapshot to a synchronous callback.
    /// The status callback also receives the initial snapshot. Both callbacks should return
    /// promptly and neither should invoke a runtime action synchronously.
    pub async fn new(
        settings: RuntimeSettings,
        last_lines: impl Fn() -> Vec<String> + Send + Sync + 'static,
        on_status: impl Fn(&RuntimeStatus) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::with_pid_file(settings, PathBuf::from(PID_FILE), last_lines, on_status).await
    }

    async fn with_pid_file(
        settings: RuntimeSettings,
        pid_file: PathBuf,
        last_lines: impl Fn() -> Vec<String> + Send + Sync + 'static,
        on_status: impl Fn(&RuntimeStatus) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let process = Process::adopt(&pid_file)?;
        let adopted = process.as_ref().map(Process::identity);
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, settings.port));
        let ready_timeout = settings.ready_timeout;
        let autorestart = settings.autorestart;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(PROBE_TIMEOUT)
            .build()
            .map_err(io::Error::other)?;
        let latest = Arc::new(RwLock::new(None));
        let io = RuntimeAdapter {
            settings: Arc::new(settings),
            pid_file,
            process,
            client,
            address,
            ready_url: format!("http://{address}/system_stats"),
            origin: Instant::now(),
            latest: Arc::clone(&latest),
            last_lines: Box::new(last_lines),
            on_status: Box::new(on_status),
        };
        let supervisor = Supervisor::new(io, adopted, ready_timeout, autorestart)
            .await
            .map_err(|_| io::Error::other("unable to inspect the ComfyUI port"))?;
        let inner = Arc::new(Inner {
            supervisor: Arc::new(Mutex::new(supervisor)),
            gate: Arc::new(Mutex::new(())),
            latest,
        });
        tokio::spawn(monitor(Arc::downgrade(&inner)));
        Ok(Self(inner))
    }

    /// Read the current published snapshot without waiting for maintenance or a probe.
    pub fn snapshot(&self) -> RuntimeStatus {
        self.0
            .latest
            .read()
            .expect("snapshot lock")
            .clone()
            .expect("initial snapshot")
    }

    /// Accept a start once the gate is acquired and process state is checked.
    pub async fn start(&self) -> Result<RuntimeStatus, ActionError> {
        self.try_maintenance()?.change(RuntimeAction::Start).await
    }

    /// Accept a stop. The returned snapshot can be `Stopping` while termination proceeds.
    pub async fn stop(&self) -> Result<RuntimeStatus, ActionError> {
        self.try_maintenance()?.change(RuntimeAction::Stop).await
    }

    /// Accept a restart while retaining one maintenance permit through stop and launch.
    pub async fn restart(&self) -> Result<RuntimeStatus, ActionError> {
        self.try_maintenance()?.restart().await
    }

    /// Wait for the shared maintenance gate. Start, stop and restart answer `Busy` until the
    /// returned permit is dropped.
    pub async fn maintenance(&self) -> MaintenancePermit {
        let guard = Arc::clone(&self.0.gate).lock_owned().await;
        MaintenancePermit {
            inner: Arc::clone(&self.0),
            guard,
        }
    }

    /// Try to reserve the shared maintenance gate before reading process state.
    pub fn try_maintenance(&self) -> Result<MaintenancePermit, ActionError> {
        let guard = Arc::clone(&self.0.gate)
            .try_lock_owned()
            .map_err(|_| ActionError::Busy)?;
        Ok(MaintenancePermit {
            inner: Arc::clone(&self.0),
            guard,
        })
    }
}

/// Exclusive access to ComfyUI maintenance. It may be transferred to a restart without
/// dropping and reacquiring the gate.
pub struct MaintenancePermit {
    inner: Arc<Inner>,
    guard: OwnedMutexGuard<()>,
}

impl MaintenancePermit {
    /// Accept a restart under this existing permit and keep it through the effects.
    pub async fn restart(self) -> Result<RuntimeStatus, ActionError> {
        self.change(RuntimeAction::Restart).await
    }

    /// Wait for the stop and launch effects, leaving readiness checks to the monitor.
    pub(crate) async fn restart_to_launch(self) -> Result<RuntimeStatus, ActionError> {
        let (_, task) = self.schedule(RuntimeAction::Restart).await?;
        task.await.map_err(|_| ActionError::Internal)
    }

    async fn change(self, action: RuntimeAction) -> Result<RuntimeStatus, ActionError> {
        let (snapshot, _) = self.schedule(action).await?;
        Ok(snapshot)
    }

    async fn schedule(
        self,
        action: RuntimeAction,
    ) -> Result<(RuntimeStatus, JoinHandle<RuntimeStatus>), ActionError> {
        let mut supervisor = Arc::clone(&self.inner.supervisor).lock_owned().await;
        let plan = supervisor.plan(action).await?;
        let snapshot = supervisor.status().clone();
        let task = tokio::spawn(async move {
            let Self {
                inner: _inner,
                guard: _guard,
            } = self;
            supervisor.execute(plan).await;
            supervisor.status().clone()
        });
        Ok((snapshot, task))
    }
}

async fn monitor(inner: Weak<Inner>) {
    let mut interval = time::interval(READY_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut monitor_at = Instant::now();
    loop {
        interval.tick().await;
        let Some(inner) = inner.upgrade() else { return };
        let Ok(mut supervisor) = inner.supervisor.try_lock() else {
            continue;
        };
        let now = Instant::now();
        if supervisor.status().state != RuntimeState::Starting && now < monitor_at {
            continue;
        }
        monitor_at = now + MONITOR_INTERVAL;
        let restart = supervisor.monitor().await;
        drop(supervisor);

        // The gate is always acquired before the execution lock for a lifecycle action.
        if matches!(restart, Ok(true))
            && let Ok(_guard) = inner.gate.try_lock()
        {
            let mut supervisor = inner.supervisor.lock().await;
            if let Ok(Some(plan)) = supervisor.plan_automatic_restart().await {
                supervisor.execute(plan).await;
            }
        }
    }
}

struct RuntimeAdapter {
    settings: Arc<RuntimeSettings>,
    pid_file: PathBuf,
    process: Option<Process>,
    client: reqwest::Client,
    address: SocketAddr,
    ready_url: String,
    origin: Instant,
    latest: Snapshot,
    last_lines: Box<dyn Fn() -> Vec<String> + Send + Sync>,
    on_status: StatusCallback,
}

impl RuntimeIo for RuntimeAdapter {
    fn now(&self) -> RuntimeTime {
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        RuntimeTime {
            elapsed: self.origin.elapsed(),
            unix_ms: u64::try_from(unix_ms).unwrap_or(u64::MAX),
        }
    }

    async fn port_open(&self) -> Result<bool, RuntimeIoError> {
        if !cfg!(target_os = "linux") {
            return Ok(false);
        }
        match time::timeout(PROBE_TIMEOUT, TcpStream::connect(self.address)).await {
            Ok(Ok(_)) => Ok(true),
            Ok(Err(error)) if error.kind() == io::ErrorKind::ConnectionRefused => Ok(false),
            Ok(Err(error)) => Err(failed("connect to the loopback port", &error)),
            Err(error) => Err(failed("connect to the loopback port", &error)),
        }
    }

    async fn ready(&self, timeout: Duration) -> bool {
        if !cfg!(target_os = "linux") {
            return false;
        }
        self.client
            .get(&self.ready_url)
            .timeout(PROBE_TIMEOUT.min(timeout))
            .send()
            .await
            .is_ok_and(|response| response.status() == reqwest::StatusCode::OK)
    }

    async fn launch(&mut self) -> Result<ProcessIdentity, RuntimeIoError> {
        let settings = Arc::clone(&self.settings);
        let pid_file = self.pid_file.clone();
        let process = tokio::task::spawn_blocking(move || Process::launch(&settings, &pid_file))
            .await
            .map_err(|error| failed("join the launch task", &error))?
            .map_err(|error| failed("launch the process", &error))?;
        let identity = process.identity();
        self.process = Some(process);
        Ok(identity)
    }

    fn inspect(&mut self) -> Result<ProcessState, RuntimeIoError> {
        let process = self.process.as_mut().ok_or(RuntimeIoError)?;
        let state = process
            .inspect()
            .map_err(|error| failed("inspect the owned process", &error))?;
        if matches!(state, ProcessState::Exited { .. }) {
            self.clear_pid_file();
            self.process = None;
        }
        Ok(state)
    }

    async fn stop(&mut self) -> Result<(), RuntimeIoError> {
        let mut process = self.process.take().ok_or(RuntimeIoError)?;
        let (process, result) = tokio::task::spawn_blocking(move || {
            let result = process.stop();
            (process, result)
        })
        .await
        .map_err(|error| failed("join the stop task", &error))?;
        if let Err(error) = result {
            self.process = Some(process);
            return Err(failed("stop the owned process group", &error));
        }
        self.clear_pid_file();
        Ok(())
    }

    fn last_lines(&self) -> Vec<String> {
        (self.last_lines)()
    }

    fn publish(&self, status: &RuntimeStatus) {
        *self.latest.write().expect("snapshot lock") = Some(status.clone());
        (self.on_status)(status);
    }
}

impl RuntimeAdapter {
    fn clear_pid_file(&self) {
        if let Err(error) = process::remove_pid_file(&self.pid_file) {
            failed("remove the PID file", &error);
        }
    }
}

fn failed(operation: &'static str, error: &dyn std::fmt::Display) -> RuntimeIoError {
    tracing::warn!(operation, %error, "ComfyUI supervisor operation failed");
    RuntimeIoError
}
