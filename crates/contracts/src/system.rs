use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Cached platform and hardware snapshot.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct SystemInfo {
    /// Deployment platform.
    pub platform: SystemPlatform,
    /// RunPod pod ID, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pod_id: Option<String>,
    /// Public IP reported by the platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub public_ip: Option<String>,
    /// GPU inventory with VRAM usage.
    pub gpus: Vec<GpuInfo>,
    /// Reason why the GPU inventory is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gpu_reason: Option<GpuReason>,
    /// CUDA driver version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cuda_driver: Option<String>,
    /// Cached PyTorch probe.
    pub torch: TorchProbe,
    /// Storage snapshots.
    pub disks: Vec<DiskInfo>,
    /// Container CPU use in percent of its CPU allotment, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cpu_percent: Option<u8>,
    /// Container RAM use, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory: Option<MemoryInfo>,
    /// Component versions.
    pub versions: SystemVersions,
    /// Expected scheme for the manager origin.
    pub secure_hint: SchemeHint,
}

/// Deployment platform.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum SystemPlatform {
    /// RunPod.
    Runpod,
    /// VastAI.
    Vast,
    /// Local or unknown hosting platform.
    Local,
}

/// One GPU in the system inventory.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct GpuInfo {
    /// Device index.
    pub index: u32,
    /// Device name.
    pub name: String,
    /// Total VRAM in bytes.
    pub vram_total: u64,
    /// Used VRAM in bytes.
    pub vram_used: u64,
    /// GPU utilization in percent, if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub utilization: Option<u8>,
    /// Driver version.
    pub driver: String,
}

/// Reason for an empty GPU inventory.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum GpuReason {
    /// No GPU was detected.
    NoGpu,
}

/// Result of the startup PyTorch probe.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct TorchProbe {
    /// Probe lifecycle.
    pub state: TorchState,
    /// Whether PyTorch can use CUDA.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cuda_available: Option<bool>,
    /// PyTorch version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub torch_version: Option<String>,
    /// PyTorch CUDA build version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cuda_version: Option<String>,
    /// PyTorch default device name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_name: Option<String>,
}

/// Lifecycle of the startup PyTorch probe.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum TorchState {
    /// Probe has not finished.
    Pending,
    /// Probe reported successfully.
    Ok,
    /// Probe failed or timed out.
    Failed,
}

/// Capacity for a mount point.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct DiskInfo {
    /// Container mount path.
    pub mount: String,
    /// Available bytes.
    pub free: u64,
    /// Total bytes.
    pub total: u64,
}

/// RAM use of the container.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct MemoryInfo {
    /// Used bytes.
    pub used: u64,
    /// Total bytes.
    pub total: u64,
}

/// Version metadata for the container and installed programs.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct SystemVersions {
    /// Manager version.
    pub manager: String,
    /// Manager git commit.
    pub commit: String,
    /// Build-time image tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_tag: Option<String>,
    /// ComfyUI git commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub comfyui_commit: Option<String>,
    /// ComfyUI commit date in epoch milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub comfyui_date_ms: Option<u64>,
    /// Python version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub python: Option<String>,
}

/// Scheme suggested by the deployment platform.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum SchemeHint {
    /// HTTPS is expected.
    Https,
    /// Plain HTTP is expected.
    Http,
}

/// A link to a container service.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct ServiceLink {
    /// Service identifier.
    pub service: ServiceName,
    /// Display label.
    pub label: String,
    /// Service port.
    pub port: u16,
    /// Absolute URL when the kind is absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// How the browser resolves the link.
    pub kind: LinkKind,
}

/// Identifies a container service.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum ServiceName {
    /// ComfyUI.
    Comfyui,
    /// JupyterLab.
    Jupyter,
    /// Resource Manager.
    Manager,
    /// Legacy nginx proxy.
    Nginx,
    /// Quick tunnel for a service.
    Tunnel,
}

/// How a service link is resolved.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// Use the supplied absolute URL.
    Absolute,
    /// Use the current host with the supplied port.
    SameHost,
}
