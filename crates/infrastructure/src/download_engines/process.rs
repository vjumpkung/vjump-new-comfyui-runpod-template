use std::{
    io,
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

use application::acquisition::{AdapterFailure, TokenReason};
use domain::acquisition::FailureCode;
use serde::Deserialize;
use tokio::{
    fs,
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::Mutex,
    task::JoinHandle,
};

use super::{engine_failure, io_failure, scrub_command};

pub(super) struct HfDownload<'a> {
    pub repo: &'a str,
    pub path: &'a str,
    pub revision: &'a str,
    pub repo_type: Option<&'a str>,
    pub token: Option<&'a str>,
}

pub(super) enum HfStartError {
    Launch,
    Setup(AdapterFailure),
}

pub(super) struct Process {
    child: Child,
    bytes: Arc<Mutex<DriveProgress>>,
    reader: Option<JoinHandle<AdapterFailure>>,
    hf: Option<HfOutput>,
}

struct HfOutput {
    root: PathBuf,
    file: PathBuf,
    output: PathBuf,
}

#[derive(Default, Deserialize)]
struct DriveLine {
    done: Option<u64>,
    total: Option<u64>,
    error: Option<String>,
}

#[derive(Default)]
struct DriveProgress {
    done: u64,
    total: Option<u64>,
}

impl Process {
    pub async fn hf(
        program: &Path,
        staging: &Path,
        output: PathBuf,
        source: HfDownload<'_>,
    ) -> Result<Self, HfStartError> {
        let path = Path::new(source.path);
        if source.path.is_empty()
            || source.path.contains('\\')
            || !path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            || source
                .repo_type
                .is_some_and(|kind| !matches!(kind, "dataset" | "space"))
        {
            return Err(HfStartError::Setup(AdapterFailure::permanent(
                FailureCode::Unsupported,
            )));
        }

        let work = staging.join(".hf");
        match fs::remove_dir_all(&work).await {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(HfStartError::Setup(io_failure(&error))),
        }
        fs::create_dir(&work)
            .await
            .map_err(|error| HfStartError::Setup(io_failure(&error)))?;
        let root = work.join("download");
        let mut command = child_command(program);
        command
            .arg("download")
            .arg(format!("--revision={}", source.revision))
            .arg("--local-dir")
            .arg(&root)
            .env("HF_HOME", work.join("home"))
            .env_remove("HF_TOKEN_PATH")
            .env("HF_ENDPOINT", "https://huggingface.co")
            .env("HF_HUB_DISABLE_XET", "1")
            .env_remove("HF_DEBUG")
            .env_remove("HF_HUB_VERBOSITY")
            .env("HF_HUB_DISABLE_TELEMETRY", "1")
            .env("HF_HUB_DOWNLOAD_TIMEOUT", "60")
            .stderr(Stdio::piped());
        if let Some(repo_type) = source.repo_type {
            command.arg(format!("--repo-type={repo_type}"));
        }
        command.args(["--", source.repo, source.path]);
        if let Some(token) = source.token {
            command
                .env("HF_TOKEN", token)
                .env_remove("HF_HUB_DISABLE_IMPLICIT_TOKEN");
        } else {
            command.env("HF_HUB_DISABLE_IMPLICIT_TOKEN", "1");
        }
        let mut child = command.spawn().map_err(|_| HfStartError::Launch)?;
        let stderr = child
            .stderr
            .take()
            .ok_or(HfStartError::Setup(engine_failure()))?;
        let reason = if source.token.is_some() {
            TokenReason::Rejected
        } else {
            TokenReason::Missing
        };
        Ok(Self {
            child,
            bytes: Arc::default(),
            reader: Some(tokio::spawn(hf_diagnostics(stderr, reason))),
            hf: Some(HfOutput {
                file: root.join(path),
                root,
                output,
            }),
        })
    }

    pub async fn drive(
        python: &Path,
        driver: &Path,
        output: &Path,
        url: &str,
    ) -> Result<Self, AdapterFailure> {
        if url.contains(['\r', '\n']) {
            return Err(AdapterFailure::permanent(FailureCode::Unsupported));
        }
        let mut child = child_command(python)
            .arg(driver)
            .arg("download")
            .arg(output)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| io_failure(&error))?;
        let stdout = child.stdout.take().ok_or_else(engine_failure)?;
        let mut stdin = child.stdin.take().ok_or_else(engine_failure)?;
        let bytes = Arc::new(Mutex::new(DriveProgress::default()));
        let reader = tokio::spawn(drive_progress(stdout, bytes.clone()));
        let mut this = Self {
            child,
            bytes,
            reader: Some(reader),
            hf: None,
        };
        if let Err(error) = stdin.write_all(format!("{url}\n").as_bytes()).await {
            let _ = this.stop().await;
            return Err(io_failure(&error));
        }
        drop(stdin);
        Ok(this)
    }

    pub async fn check(&mut self) -> Result<bool, AdapterFailure> {
        let Some(exit) = self.child.try_wait().map_err(|error| io_failure(&error))? else {
            return Ok(false);
        };
        let diagnostics = match self.reader.take() {
            Some(reader) => reader.await.unwrap_or_else(|_| engine_failure()),
            None => engine_failure(),
        };
        if !exit.success() {
            return Err(diagnostics);
        }
        if let Some(hf) = self.hf.take() {
            let file = fs::symlink_metadata(&hf.file)
                .await
                .map_err(|error| io_failure(&error))?;
            if !file.is_file() {
                return Err(engine_failure());
            }
            fs::rename(&hf.file, &hf.output)
                .await
                .map_err(|error| io_failure(&error))?;
        }
        Ok(true)
    }

    pub async fn progress(&self) -> (u64, Option<u64>) {
        if let Some(hf) = &self.hf {
            return (hf.bytes().await, None);
        }
        let bytes = self.bytes.lock().await;
        (bytes.done, bytes.total)
    }

    pub async fn stop(&mut self) -> Result<(), AdapterFailure> {
        if self
            .child
            .try_wait()
            .map_err(|error| io_failure(&error))?
            .is_none()
        {
            kill_process_group(&mut self.child).map_err(|error| io_failure(&error))?;
            self.child
                .wait()
                .await
                .map_err(|error| io_failure(&error))?;
        }
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
        let _ = kill_process_group(&mut self.child);
    }
}

impl HfOutput {
    async fn bytes(&self) -> u64 {
        if let Ok(file) = fs::metadata(&self.file).await {
            return file.len();
        }
        let mut max = 0;
        let mut directories = vec![self.root.join(".cache/huggingface/download")];
        while let Some(directory) = directories.pop() {
            let Ok(mut entries) = fs::read_dir(directory).await else {
                continue;
            };
            while let Ok(Some(entry)) = entries.next_entry().await {
                if let Ok(file_type) = entry.file_type().await {
                    if file_type.is_dir() {
                        directories.push(entry.path());
                    } else if file_type.is_file()
                        && entry
                            .path()
                            .extension()
                            .is_some_and(|ext| ext == "incomplete")
                        && let Ok(metadata) = entry.metadata().await
                    {
                        max = max.max(metadata.len());
                    }
                }
            }
        }
        max
    }
}

fn child_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    scrub_command(&mut command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: the callback only uses non-allocating syscalls before exec.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    command
}

fn kill_process_group(child: &mut Child) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(id) = child.id() {
        let id = i32::try_from(id).map_err(|_| io::ErrorKind::InvalidInput)?;
        // The command was placed in its own process group and its unreaped
        // child PID cannot be reused.
        if unsafe { libc::kill(-id, libc::SIGKILL) } == -1 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        return Ok(());
    }
    child.start_kill()
}

async fn hf_diagnostics(mut stderr: impl AsyncRead + Unpin, reason: TokenReason) -> AdapterFailure {
    // Only retain enough private diagnostic text to classify failures.
    let mut tail = Vec::new();
    let mut chunk = [0u8; 8192];
    while let Ok(count @ 1..) = stderr.read(&mut chunk).await {
        if tail.len() + count > 32 * 1024 {
            tail.drain(..count);
        }
        tail.extend_from_slice(&chunk[..count]);
    }
    let text = String::from_utf8_lossy(&tail).to_ascii_lowercase();
    if text.contains("no space left on device") || text.contains("[errno 28]") {
        AdapterFailure::permanent(FailureCode::DiskFull)
    } else if text.contains("gatedrepoerror") || http_error(&text, &[401, 403]) {
        AdapterFailure::token_required(reason)
    } else if http_error(&text, &[404, 410]) || text.contains("entrynotfounderror") {
        AdapterFailure::permanent(FailureCode::NotFound)
    } else if text.contains("server error")
        || text.contains("connecterror")
        || text.contains("readerror")
        || text.contains("timeout")
        || text.contains("transporterror")
    {
        AdapterFailure::network()
    } else {
        engine_failure()
    }
}

fn http_error(text: &str, statuses: &[u16]) -> bool {
    statuses
        .iter()
        .any(|status| text.contains(&format!("{status} client error")))
}

async fn drive_progress(
    stdout: impl AsyncRead + Unpin,
    bytes: Arc<Mutex<DriveProgress>>,
) -> AdapterFailure {
    let mut stdout = BufReader::new(stdout).lines();
    let mut result = engine_failure();
    while let Ok(Some(line)) = stdout.next_line().await {
        let Some(parsed) = line
            .strip_prefix("@vj-gdown ")
            .and_then(|json| serde_json::from_str::<DriveLine>(json).ok())
        else {
            continue;
        };
        if let Some(done) = parsed.done {
            *bytes.lock().await = DriveProgress {
                done,
                total: parsed.total,
            };
        }
        if let Some(error) = parsed.error {
            result = match error.as_str() {
                "network" | "service" => AdapterFailure::network(),
                "not_found" => AdapterFailure::permanent(FailureCode::NotFound),
                "quota" | "permission" => AdapterFailure::permanent(FailureCode::Forbidden),
                "disk" => AdapterFailure::permanent(FailureCode::DiskFull),
                _ => engine_failure(),
            };
        }
    }
    result
}
