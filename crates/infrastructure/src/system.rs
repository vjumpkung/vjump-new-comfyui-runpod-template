//! Cached system probes and service links (FR-BE-SYS-1..7).

mod resources;

#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    process::Output,
    time::Duration,
};

use serde::Deserialize;
use tokio::{
    process::Command,
    sync::watch,
    time::{self, Instant, MissedTickBehavior},
};

const PYTHON: &str = "/opt/venv/bin/python";
const VOLUME: &str = "/notebooks/my-runpod-volume";
const REFRESH: Duration = Duration::from_secs(5);
const QUICK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const TORCH_PROBE_TIMEOUT: Duration = Duration::from_secs(60);
const GPU_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

const TORCH_SCRIPT: &str = r#"
import json
import torch

available = torch.cuda.is_available()
device_name = None
if available:
    try:
        device_name = torch.cuda.get_device_name(0)
    except (RuntimeError, AssertionError):
        pass
print(json.dumps({
    "cuda_available": available,
    "torch_version": torch.__version__,
    "cuda_version": torch.version.cuda,
    "device_name": device_name,
}))
"#;

// On a MIG-enabled GPU the parent device cannot report memory, so each MIG instance is read.
// MIG instances report no utilization.
const NVML_SCRIPT: &str = r#"
import json
import pynvml


def text(value):
    return value.decode() if isinstance(value, bytes) else value


def read(handle):
    memory = pynvml.nvmlDeviceGetMemoryInfo(handle)
    try:
        utilization = pynvml.nvmlDeviceGetUtilizationRates(handle).gpu
    except pynvml.NVMLError:
        utilization = None
    return {
        "name": text(pynvml.nvmlDeviceGetName(handle)),
        "vram_total": memory.total,
        "vram_used": memory.used,
        "utilization": utilization,
    }


pynvml.nvmlInit()
try:
    gpus = []
    for index in range(pynvml.nvmlDeviceGetCount()):
        handle = pynvml.nvmlDeviceGetHandleByIndex(index)
        try:
            current, _ = pynvml.nvmlDeviceGetMigMode(handle)
            mig = current == pynvml.NVML_DEVICE_MIG_ENABLE
        except pynvml.NVMLError:
            mig = False
        instances = []
        if mig:
            for slot in range(pynvml.nvmlDeviceGetMaxMigDeviceCount(handle)):
                try:
                    instance = pynvml.nvmlDeviceGetMigDeviceHandleByIndex(handle, slot)
                    instances.append(read(instance))
                except pynvml.NVMLError:
                    continue
        gpus.extend(instances or [read(handle)])
    driver = text(pynvml.nvmlSystemGetDriverVersion())
    try:
        cuda = pynvml.nvmlSystemGetCudaDriverVersion_v2()
    except (pynvml.NVMLError, AttributeError):
        try:
            cuda = pynvml.nvmlSystemGetCudaDriverVersion()
        except pynvml.NVMLError:
            cuda = None
finally:
    pynvml.nvmlShutdown()
print(json.dumps({"gpus": gpus, "driver": driver, "cuda_driver": cuda}))
"#;

/// Values supplied by the manager's startup configuration.
#[derive(Clone)]
pub struct SystemOptions {
    pub runpod_pod_id: String,
    /// A Vast container label, or a container ID accompanied by a public IP.
    pub has_vast_identity: bool,
    pub public_ip: Option<IpAddr>,
    pub vast_ports: BTreeMap<u16, u16>,
    pub comfy_url: Option<String>,
    pub jupyter_url: Option<String>,
    pub comfy_port: u16,
    pub jupyter_port: u16,
    pub manager_port: u16,
    pub comfy_path: PathBuf,
    pub manager_version: String,
    pub manager_commit: String,
    pub image_tag: Option<String>,
}

impl Default for SystemOptions {
    fn default() -> Self {
        Self {
            runpod_pod_id: String::new(),
            has_vast_identity: false,
            public_ip: None,
            vast_ports: BTreeMap::new(),
            comfy_url: None,
            jupyter_url: None,
            comfy_port: 8188,
            jupyter_port: 8888,
            manager_port: 8000,
            comfy_path: PathBuf::from("/notebooks/ComfyUI"),
            manager_version: env!("CARGO_PKG_VERSION").to_owned(),
            manager_commit: option_env!("GIT_COMMIT").unwrap_or("unknown").to_owned(),
            image_tag: option_env!("IMAGE_TAG").map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    RunPod,
    Vast,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureHint {
    Https,
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuReason {
    NoGpu,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    pub index: u32,
    pub name: String,
    pub vram_total: u64,
    pub vram_used: u64,
    pub utilization: Option<u8>,
    pub driver: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TorchState {
    Pending,
    Ok,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Torch {
    pub state: TorchState,
    pub cuda_available: Option<bool>,
    pub torch_version: Option<String>,
    pub cuda_version: Option<String>,
    pub device_name: Option<String>,
}

impl Torch {
    fn with_state(state: TorchState) -> Self {
        Self {
            state,
            cuda_available: None,
            torch_version: None,
            cuda_version: None,
            device_name: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub mount: String,
    pub free: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub used: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    pub manager: String,
    pub commit: String,
    pub image_tag: Option<String>,
    pub comfyui_commit: Option<String>,
    pub comfyui_date_ms: Option<u64>,
    pub python: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Comfyui,
    Jupyter,
    Manager,
    Nginx,
    Tunnel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Absolute,
    SameHost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceLink {
    pub service: Service,
    pub label: String,
    pub port: u16,
    pub url: Option<String>,
    pub kind: LinkKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSnapshot {
    pub platform: Platform,
    pub pod_id: Option<String>,
    pub public_ip: Option<IpAddr>,
    pub gpus: Vec<Gpu>,
    pub gpu_reason: Option<GpuReason>,
    pub nvml_gpu_detected: bool,
    pub cuda_driver: Option<String>,
    pub torch: Torch,
    pub disks: Vec<Disk>,
    pub cpu_percent: Option<u8>,
    pub memory: Option<Memory>,
    pub versions: Versions,
    pub secure_hint: SecureHint,
    links: Vec<ServiceLink>,
}

impl SystemSnapshot {
    fn new(options: &SystemOptions) -> Self {
        let pod_id = (!options.runpod_pod_id.is_empty()).then(|| options.runpod_pod_id.clone());
        let platform = if pod_id.is_some() {
            Platform::RunPod
        } else if options.has_vast_identity {
            Platform::Vast
        } else {
            Platform::Local
        };
        let public_ip = options.public_ip.filter(|_| platform == Platform::Vast);
        let links = [
            (
                Service::Comfyui,
                "ComfyUI",
                options.comfy_port,
                options.comfy_url.as_deref(),
            ),
            (
                Service::Jupyter,
                "JupyterLab",
                options.jupyter_port,
                options.jupyter_url.as_deref(),
            ),
            (
                Service::Manager,
                "Resource Manager",
                options.manager_port,
                None,
            ),
            (Service::Nginx, "nginx", 3001, None),
        ]
        .into_iter()
        .map(|(service, label, port, override_url)| {
            let url = override_url
                .filter(|url| !url.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    pod_id
                        .as_ref()
                        .map(|pod| format!("https://{pod}-{port}.proxy.runpod.net"))
                })
                .or_else(|| {
                    let ip = public_ip?;
                    let external_port = options
                        .vast_ports
                        .get(&port)
                        .copied()
                        .filter(|&port| port != 0)?;
                    Some(format!("http://{}", SocketAddr::new(ip, external_port)))
                });
            let kind = if url.is_some() {
                LinkKind::Absolute
            } else {
                LinkKind::SameHost
            };
            ServiceLink {
                service,
                label: label.to_owned(),
                port,
                url,
                kind,
            }
        })
        .collect();
        Self {
            platform,
            pod_id,
            public_ip,
            gpus: Vec::new(),
            gpu_reason: None,
            nvml_gpu_detected: false,
            cuda_driver: None,
            torch: Torch::with_state(TorchState::Pending),
            disks: Vec::new(),
            cpu_percent: None,
            memory: None,
            versions: Versions {
                manager: options.manager_version.clone(),
                commit: options.manager_commit.clone(),
                image_tag: options.image_tag.clone(),
                comfyui_commit: None,
                comfyui_date_ms: None,
                python: None,
            },
            secure_hint: if platform == Platform::RunPod {
                SecureHint::Https
            } else {
                SecureHint::Http
            },
            links,
        }
    }

    /// The configured services followed by currently active quick tunnels.
    pub fn links(&self, active_tunnels: &[ServiceLink]) -> Vec<ServiceLink> {
        self.links.iter().chain(active_tunnels).cloned().collect()
    }

    fn update_hardware(
        &mut self,
        gpu: Option<GpuSample>,
        disks: [Option<Disk>; 2],
        cpu_percent: Option<u8>,
        memory: Option<Memory>,
    ) {
        if let Some(gpu) = gpu {
            self.gpus = gpu.gpus;
            self.cuda_driver = gpu.cuda_driver;
            self.nvml_gpu_detected = gpu.from_nvml && !self.gpus.is_empty();
        }
        self.gpu_reason = self.gpus.is_empty().then_some(GpuReason::NoGpu);

        for disk in disks.into_iter().flatten() {
            match self
                .disks
                .iter_mut()
                .find(|cached| cached.mount == disk.mount)
            {
                Some(cached) => *cached = disk,
                None => self.disks.push(disk),
            }
        }
        self.cpu_percent = cpu_percent.or(self.cpu_percent);
        self.memory = memory.or(self.memory);
    }

    fn same_telemetry(&self, previous: &Self) -> bool {
        self.gpus == previous.gpus
            && self.disks == previous.disks
            && self.cpu_percent == previous.cpu_percent
            && self.memory == previous.memory
            && self.torch == previous.torch
    }
}

/// Access to cached snapshots and rate-limited telemetry updates.
#[derive(Clone)]
pub struct System {
    cache: watch::Receiver<SystemSnapshot>,
    clients: watch::Sender<usize>,
}

impl System {
    /// Builds the initial snapshot without launching probes.
    pub fn new(options: SystemOptions) -> Self {
        Self::channels(&options).0
    }

    /// Launches startup probes and refreshes hardware (GPU, disk, CPU and RAM) while clients are
    /// connected. Calls on_update when GPU, disk, CPU, RAM or Torch telemetry changes, at most
    /// once per five seconds.
    pub fn start(
        options: SystemOptions,
        mut shutdown: watch::Receiver<bool>,
        on_update: impl Fn(SystemSnapshot) + Send + Sync + 'static,
    ) -> Self {
        let (system, cache) = Self::channels(&options);
        let clients = system.clients.subscribe();
        let mut lifetime = clients.clone();
        let reader = system.cache.clone();
        let initial = system.snapshot();
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stopped| *stopped) => {}
                _ = async { while lifetime.changed().await.is_ok() {} } => {}
                _ = async {
                    tokio::join!(
                        refresh_hardware(&cache, clients),
                        probe_torch(&cache),
                        probe_versions(&cache, &options.comfy_path),
                        relay_updates(reader, initial, on_update),
                    );
                } => {}
            }
        });
        system
    }

    fn channels(options: &SystemOptions) -> (Self, watch::Sender<SystemSnapshot>) {
        let (cache_tx, cache) = watch::channel(SystemSnapshot::new(options));
        let (clients, _) = watch::channel(0);
        (Self { cache, clients }, cache_tx)
    }

    /// Returns the latest cached snapshot without touching the filesystem or running a tool.
    pub fn snapshot(&self) -> SystemSnapshot {
        self.cache.borrow().clone()
    }

    /// Hold the returned guard for the lifetime of a connected WebSocket.
    pub fn connect_client(&self) -> SystemClient {
        self.clients.send_modify(|count| *count += 1);
        SystemClient(self.clients.clone())
    }
}

#[must_use = "hold this guard while the WebSocket is connected"]
pub struct SystemClient(watch::Sender<usize>);

impl Drop for SystemClient {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

async fn relay_updates(
    mut cache: watch::Receiver<SystemSnapshot>,
    mut last: SystemSnapshot,
    on_update: impl Fn(SystemSnapshot),
) {
    let mut next_update = Instant::now();
    while cache.changed().await.is_ok() {
        if cache.borrow_and_update().same_telemetry(&last) {
            continue;
        }
        time::sleep_until(next_update).await;
        let snapshot = cache.borrow_and_update().clone();
        if !snapshot.same_telemetry(&last) {
            on_update(snapshot.clone());
            last = snapshot;
            next_update = Instant::now() + REFRESH;
        }
    }
}

async fn refresh_hardware(cache: &watch::Sender<SystemSnapshot>, clients: watch::Receiver<usize>) {
    poll_hardware(clients, || async {
        let (local, cpu_percent) = tokio::join!(
            async {
                tokio::task::spawn_blocking(|| {
                    (
                        [probe_disk(Path::new(VOLUME)), probe_disk(Path::new("/"))],
                        resources::probe_memory(Path::new("/")),
                    )
                })
                .await
                .unwrap_or_default()
            },
            resources::probe_cpu(Path::new("/")),
        );
        let (disks, memory) = local;
        // The GPU probe runs after the CPU window so the Python NVML process is not counted in it.
        let gpu = match probe_nvml().await {
            Some(gpu) => Some(gpu),
            None => probe_smi().await,
        };
        cache.send_modify(|snapshot| snapshot.update_hardware(gpu, disks, cpu_percent, memory));
    })
    .await;
}

async fn poll_hardware<F, Fut>(clients: watch::Receiver<usize>, mut probe: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut ticks = time::interval_at(Instant::now() + REFRESH, REFRESH);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    probe().await;
    loop {
        ticks.tick().await;
        if *clients.borrow() != 0 {
            probe().await;
        }
    }
}

async fn command_output(mut command: Command, timeout: Duration) -> Option<Output> {
    command.kill_on_drop(true);
    time::timeout(timeout, command.output()).await.ok()?.ok()
}

#[derive(Deserialize)]
struct TorchOutput {
    cuda_available: bool,
    torch_version: String,
    cuda_version: Option<String>,
    device_name: Option<String>,
}

fn parse_torch(stdout: &[u8]) -> Option<Torch> {
    let stdout = std::str::from_utf8(stdout).ok()?;
    let result: TorchOutput = stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())?;
    Some(Torch {
        state: TorchState::Ok,
        cuda_available: Some(result.cuda_available),
        torch_version: Some(result.torch_version),
        cuda_version: result.cuda_version,
        device_name: result.device_name,
    })
}

async fn probe_torch(cache: &watch::Sender<SystemSnapshot>) {
    let mut command = Command::new(PYTHON);
    command.args(["-c", TORCH_SCRIPT]);
    let torch = command_output(command, TORCH_PROBE_TIMEOUT)
        .await
        .filter(|output| output.status.success())
        .and_then(|output| parse_torch(&output.stdout))
        .unwrap_or_else(|| Torch::with_state(TorchState::Failed));
    cache.send_modify(|snapshot| snapshot.torch = torch);
}

async fn probe_versions(cache: &watch::Sender<SystemSnapshot>, comfyui_dir: &Path) {
    let (python, commit) = tokio::join!(probe_python_version(), probe_commit(comfyui_dir));
    cache.send_modify(|snapshot| {
        snapshot.versions.python = python;
        if let Some((commit, date)) = commit {
            snapshot.versions.comfyui_commit = Some(commit);
            snapshot.versions.comfyui_date_ms = Some(date);
        }
    });
}

async fn probe_python_version() -> Option<String> {
    let mut command = Command::new(PYTHON);
    command.arg("--version");
    let output = command_output(command, QUICK_PROBE_TIMEOUT).await?;
    if !output.status.success() {
        return None;
    }
    [output.stdout, output.stderr].iter().find_map(|stream| {
        let version = std::str::from_utf8(stream)
            .ok()?
            .trim()
            .strip_prefix("Python ")?;
        Some(version.to_owned())
    })
}

async fn probe_commit(dir: &Path) -> Option<(String, u64)> {
    tokio::fs::metadata(dir.join(".git")).await.ok()?;
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(["log", "-1", "--format=%H%x09%ct", "HEAD", "--"]);
    let output = command_output(command, QUICK_PROBE_TIMEOUT).await?;
    output.status.success().then_some(())?;
    parse_git_commit(&output.stdout)
}

fn parse_git_commit(stdout: &[u8]) -> Option<(String, u64)> {
    let (commit, date) = std::str::from_utf8(stdout).ok()?.trim().split_once('\t')?;
    let date_ms = date.parse::<u64>().ok()?.checked_mul(1000)?;
    Some((commit.to_owned(), date_ms))
}

struct GpuSample {
    gpus: Vec<Gpu>,
    cuda_driver: Option<String>,
    from_nvml: bool,
}

#[derive(Deserialize)]
struct NvmlOutput {
    gpus: Vec<NvmlGpu>,
    driver: String,
    cuda_driver: Option<i64>,
}

#[derive(Deserialize)]
struct NvmlGpu {
    name: String,
    vram_total: u64,
    vram_used: u64,
    utilization: Option<u8>,
}

fn parse_nvml(stdout: &[u8]) -> Option<GpuSample> {
    let stdout = std::str::from_utf8(stdout).ok()?;
    let result: NvmlOutput = stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())?;
    let cuda_driver = result
        .cuda_driver
        .filter(|&version| version > 0 && !result.gpus.is_empty())
        .map(|version| format!("{}.{}", version / 1000, version % 1000 / 10));
    let gpus = result
        .gpus
        .into_iter()
        .zip(0..)
        .map(|(gpu, index)| Gpu {
            index,
            name: gpu.name,
            vram_total: gpu.vram_total,
            vram_used: gpu.vram_used,
            utilization: gpu.utilization,
            driver: result.driver.clone(),
        })
        .collect();
    Some(GpuSample {
        gpus,
        cuda_driver,
        from_nvml: true,
    })
}

async fn probe_nvml() -> Option<GpuSample> {
    let mut command = Command::new(PYTHON);
    command.args(["-I", "-c", NVML_SCRIPT]);
    command_output(command, GPU_PROBE_TIMEOUT)
        .await
        .filter(|output| output.status.success())
        .and_then(|output| parse_nvml(&output.stdout))
}

async fn probe_smi() -> Option<GpuSample> {
    let mut command = Command::new("nvidia-smi");
    command.args([
        "--query-gpu=index,name,memory.total,memory.used,utilization.gpu,driver_version",
        "--format=csv,noheader,nounits",
    ]);
    let output = command_output(command, QUICK_PROBE_TIMEOUT).await?;
    let explicit_absence = [&output.stdout, &output.stderr]
        .iter()
        .any(|stream| String::from_utf8_lossy(stream).contains("No devices were found"));
    let gpus = if explicit_absence {
        Vec::new()
    } else if output.status.success() {
        parse_smi_rows(&output.stdout)?
    } else {
        return None;
    };
    let cuda_driver = if gpus.is_empty() {
        None
    } else {
        // The CUDA driver version is in the summary and can be absent from GPU query fields.
        let command = Command::new("nvidia-smi");
        command_output(command, QUICK_PROBE_TIMEOUT)
            .await
            .filter(|output| output.status.success())
            .and_then(|output| parse_smi_cuda(&output.stdout))
    };
    Some(GpuSample {
        gpus,
        cuda_driver,
        from_nvml: false,
    })
}

fn parse_smi_rows(stdout: &[u8]) -> Option<Vec<Gpu>> {
    let stdout = std::str::from_utf8(stdout).ok()?;
    stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.rsplitn(5, ',').map(str::trim);
            let driver = fields.next()?.to_owned();
            // nvidia-smi prints `[N/A]` where the driver does not report utilization.
            let utilization = fields.next()?.parse().ok();
            let vram_used = mib_as_bytes(fields.next()?)?;
            let vram_total = mib_as_bytes(fields.next()?)?;
            let (index, name) = fields.next()?.split_once(',')?;
            Some(Gpu {
                index: index.trim().parse().ok()?,
                name: name.trim().trim_matches('"').replace("\"\"", "\""),
                vram_total,
                vram_used,
                utilization,
                driver,
            })
        })
        .collect()
}

fn mib_as_bytes(field: &str) -> Option<u64> {
    // nvidia-smi prints placeholders such as `[N/A]` or `[Insufficient Permissions]`.
    if field == "N/A" || (field.starts_with('[') && field.ends_with(']')) {
        return Some(0);
    }
    field.parse::<u64>().ok()?.checked_mul(1024 * 1024)
}

fn parse_smi_cuda(stdout: &[u8]) -> Option<String> {
    let stdout = std::str::from_utf8(stdout).ok()?;
    stdout.lines().find_map(|line| {
        let (_, version) = line
            .split_once("CUDA UMD Version:")
            .or_else(|| line.split_once("CUDA Version:"))?;
        let version = version.split_whitespace().next()?;
        let (major, minor) = version.split_once('.')?;
        major.parse::<u32>().ok()?;
        minor.parse::<u32>().ok()?;
        Some(version.to_owned())
    })
}

#[cfg(target_os = "linux")]
fn probe_disk(path: &Path) -> Option<Disk> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};

    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs receives a NUL-terminated path and writable storage for its output.
    if unsafe { libc::statvfs(c_path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: a successful statvfs initializes the output.
    let stats = unsafe { stats.assume_init() };
    let block_size = u128::from(stats.f_frsize);
    Some(Disk {
        mount: path.to_string_lossy().into_owned(),
        free: (u128::from(stats.f_bavail) * block_size).try_into().ok()?,
        total: (u128::from(stats.f_blocks) * block_size).try_into().ok()?,
    })
}

#[cfg(not(target_os = "linux"))]
fn probe_disk(_path: &Path) -> Option<Disk> {
    None
}
