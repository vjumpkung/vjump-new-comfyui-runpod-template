use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use tokio::{
    process::{Child, Command},
    sync::Mutex,
    time::{Instant, sleep, timeout},
};

use super::{EngineStartupError, random_hex, scrub_command};

const READY_TIMEOUT: Duration = Duration::from_secs(6);
const POLL: Duration = Duration::from_millis(50);

pub(super) struct Aria2 {
    client: Client,
    endpoint: String,
    port: u16,
    concurrency: usize,
    program: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    stopped: bool,
    generation: u64,
    daemon: Option<Daemon>,
    bandwidth_limit_bps: u64,
}

struct Daemon {
    child: Child,
    rpc_token: String,
    _config: NamedTempFile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RpcError {
    Unavailable,
    Refused,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    pub status: String,
    pub completed_length: Option<String>,
    pub total_length: Option<String>,
    pub download_speed: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

pub(super) struct Job {
    daemon: Arc<Aria2>,
    generation: u64,
    gid: String,
    url: String,
    path: PathBuf,
    relay: bool,
    authorization: Option<String>,
}

impl Aria2 {
    pub fn new(
        concurrency: usize,
        program: PathBuf,
        port: u16,
    ) -> Result<Self, EngineStartupError> {
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| EngineStartupError)?;
        Ok(Self {
            client,
            endpoint: format!("http://127.0.0.1:{port}/jsonrpc"),
            port,
            concurrency,
            program,
            state: Mutex::new(State::default()),
        })
    }

    async fn ensure_running(&self, state: &mut State) -> Result<(), RpcError> {
        if state.stopped {
            return Err(RpcError::Unavailable);
        }
        if let Some(daemon) = &mut state.daemon
            && daemon
                .child
                .try_wait()
                .map_err(|_| RpcError::Unavailable)?
                .is_none()
        {
            return Ok(());
        }
        state.daemon = None;

        // A manager killed with SIGKILL can leave aria2 alive until it notices
        // --stop-with-process. Wait for the old loopback listener to go away.
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            let mut daemon = self
                .spawn(state.bandwidth_limit_bps)
                .map_err(|_| RpcError::Unavailable)?;
            while Instant::now() < deadline {
                if daemon
                    .child
                    .try_wait()
                    .map_err(|_| RpcError::Unavailable)?
                    .is_some()
                {
                    break;
                }
                if self.rpc(&daemon, "aria2.getVersion", vec![]).await.is_ok() {
                    state.generation += 1;
                    state.daemon = Some(daemon);
                    return Ok(());
                }
                sleep(POLL).await;
            }
            if Instant::now() >= deadline {
                return Err(RpcError::Unavailable);
            }
            sleep(Duration::from_millis(200)).await;
        }
    }

    fn spawn(&self, bandwidth_limit_bps: u64) -> io::Result<Daemon> {
        let secret = random_hex::<32>()?;
        // tempfile creates this file with mode 0600 on Unix, atomically.
        let mut config = tempfile::Builder::new()
            .prefix("vjump-aria2-")
            .suffix(".conf")
            .tempfile()?;
        writeln!(config, "rpc-secret={secret}")?;
        let mut command = Command::new(&self.program);
        scrub_command(&mut command);
        command
            .arg(format!("--conf-path={}", config.path().display()))
            .arg("--enable-rpc=true")
            .arg("--rpc-listen-all=false")
            .arg(format!("--rpc-listen-port={}", self.port))
            .arg(format!("--stop-with-process={}", std::process::id()))
            .arg("--disable-ipv6=true")
            .arg("--continue=true")
            .arg("--max-connection-per-server=8")
            .arg("--split=8")
            .arg("--min-split-size=1M")
            .arg("--file-allocation=none")
            .arg("--auto-file-renaming=false")
            .arg("--max-tries=5")
            .arg("--retry-wait=3")
            .arg(format!("--max-concurrent-downloads={}", self.concurrency))
            .arg(format!(
                "--max-overall-download-limit={bandwidth_limit_bps}"
            ))
            .arg("--auto-save-interval=1")
            .arg("--allow-overwrite=true")
            .arg("--always-resume=false")
            .arg("--no-netrc=true")
            .arg("--follow-torrent=false")
            .arg("--follow-metalink=false")
            .arg("--http-accept-gzip=false")
            .arg("--quiet=true")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = command.spawn()?;
        Ok(Daemon {
            child,
            rpc_token: format!("token:{secret}"),
            _config: config,
        })
    }

    async fn rpc(
        &self,
        daemon: &Daemon,
        method: &str,
        args: Vec<Value>,
    ) -> Result<Value, RpcError> {
        let mut params = vec![json!(daemon.rpc_token)];
        params.extend(args);
        let response = self
            .client
            .post(&self.endpoint)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send()
            .await
            .map_err(|_| RpcError::Unavailable)?;
        let body: Value = response.json().await.map_err(|_| RpcError::Unavailable)?;
        body.get("result").cloned().ok_or(RpcError::Refused)
    }

    pub async fn shutdown(&self) {
        let mut state = self.state.lock().await;
        state.stopped = true;
        if let Some(mut daemon) = state.daemon.take() {
            let _ = self.rpc(&daemon, "aria2.shutdown", vec![]).await;
            if timeout(READY_TIMEOUT, daemon.child.wait()).await.is_err() {
                let _ = daemon.child.kill().await;
            }
        }
    }

    pub async fn bandwidth_limit(&self) -> u64 {
        self.state.lock().await.bandwidth_limit_bps
    }

    pub async fn set_bandwidth_limit(&self, bytes_per_second: u64) -> Result<(), RpcError> {
        let mut state = self.state.lock().await;
        self.ensure_running(&mut state).await?;
        let daemon = state.daemon.as_ref().ok_or(RpcError::Unavailable)?;
        self.rpc(
            daemon,
            "aria2.changeGlobalOption",
            vec![json!({"max-overall-download-limit": bytes_per_second.to_string()})],
        )
        .await?;
        state.bandwidth_limit_bps = bytes_per_second;
        Ok(())
    }

    #[cfg(all(test, unix))]
    pub async fn fixture_process(&self) -> (u32, PathBuf) {
        let state = self.state.lock().await;
        let daemon = state.daemon.as_ref().unwrap();
        (daemon.child.id().unwrap(), daemon._config.path().to_owned())
    }
}

impl Job {
    pub async fn start(
        daemon: Arc<Aria2>,
        url: String,
        path: &Path,
        relay: bool,
        authorization: Option<String>,
    ) -> Result<Self, RpcError> {
        let mut job = Self {
            daemon,
            generation: 0,
            gid: random_hex::<8>().map_err(|_| RpcError::Unavailable)?,
            url,
            path: path.to_owned(),
            relay,
            authorization,
        };
        job.status().await?;
        Ok(job)
    }

    pub async fn status(&mut self) -> Result<Status, RpcError> {
        let daemon = self.daemon.clone();
        let mut state = daemon.state.lock().await;
        daemon.ensure_running(&mut state).await?;
        let process = state.daemon.as_ref().ok_or(RpcError::Unavailable)?;
        if self.generation != state.generation {
            self.add(process).await?;
            self.generation = state.generation;
        }
        self.tell_status(process).await
    }

    async fn add(&self, process: &Daemon) -> Result<(), RpcError> {
        let dir = self
            .path
            .parent()
            .and_then(Path::to_str)
            .ok_or(RpcError::Refused)?;
        let file = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(RpcError::Refused)?;
        let mut options = json!({"dir":dir,"out":file,"gid":self.gid});
        if self.relay {
            options["no-proxy"] = json!("127.0.0.1");
        }
        if let Some(authorization) = &self.authorization {
            options["header"] = json!([authorization]);
        }
        let result = self
            .daemon
            .rpc(process, "aria2.addUri", vec![json!([self.url]), options])
            .await;
        match result {
            Ok(_) => Ok(()),
            Err(error) => {
                // The fixed GID covers a lost addUri response.
                self.tell_status(process)
                    .await
                    .map(|_| ())
                    .map_err(|_| error)
            }
        }
    }

    async fn tell_status(&self, process: &Daemon) -> Result<Status, RpcError> {
        let fields = json!([
            "status",
            "completedLength",
            "totalLength",
            "downloadSpeed",
            "errorCode",
            "errorMessage"
        ]);
        let result = self
            .daemon
            .rpc(process, "aria2.tellStatus", vec![json!(self.gid), fields])
            .await?;
        serde_json::from_value(result).map_err(|_| RpcError::Refused)
    }

    pub async fn control(&self, method: &str, desired: &str) -> Result<(), RpcError> {
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            {
                let mut state = self.daemon.state.lock().await;
                let Some(process) = state.daemon.as_mut() else {
                    return Ok(());
                };
                if process
                    .child
                    .try_wait()
                    .map_err(|_| RpcError::Unavailable)?
                    .is_some()
                    || self.generation != state.generation
                {
                    return Ok(());
                }
                let process = state.daemon.as_ref().ok_or(RpcError::Unavailable)?;
                let status = self.tell_status(process).await?;
                if status.status == desired
                    || matches!(status.status.as_str(), "complete" | "error" | "removed")
                {
                    return Ok(());
                }
                let result = self
                    .daemon
                    .rpc(process, method, vec![json!(self.gid)])
                    .await;
                if matches!(result, Err(RpcError::Unavailable)) {
                    return result.map(|_| ());
                }
            }
            if Instant::now() >= deadline {
                return Err(RpcError::Unavailable);
            }
            sleep(POLL).await;
        }
    }

    pub async fn resume(&mut self) -> Result<(), RpcError> {
        let status = self.status().await?;
        if status.status == "paused" {
            let state = self.daemon.state.lock().await;
            let process = state.daemon.as_ref().ok_or(RpcError::Unavailable)?;
            self.daemon
                .rpc(process, "aria2.unpause", vec![json!(self.gid)])
                .await?;
        }
        Ok(())
    }

    pub async fn forget(&self) {
        let state = self.daemon.state.lock().await;
        if self.generation == state.generation
            && let Some(process) = &state.daemon
        {
            let _ = self
                .daemon
                .rpc(process, "aria2.removeDownloadResult", vec![json!(self.gid)])
                .await;
        }
    }
}
