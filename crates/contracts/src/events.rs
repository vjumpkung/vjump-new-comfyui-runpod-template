use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::v1::{
    CatalogUpdated, DependencyMethod, DiskInfo, DownloadJob, DownloadProgress, DownloadRemoved,
    GpuInfo, LogLine, MemoryInfo, NodeItemStatus, NodeJobStatus, RuntimeStatus, TokenRequired,
    TorchProbe,
};

/// Event payloads sent over the v1 WebSocket.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum WsEvent {
    /// Initial state for the session.
    Hello(Hello),
    /// Instructs the client to reload snapshots.
    Resync(Resync),
    /// Runtime lifecycle changed.
    #[serde(rename = "runtime.status")]
    RuntimeStatus(RuntimeStatus),
    /// New program log events.
    #[serde(rename = "log.lines")]
    LogLines(LogLines),
    /// Cached system values changed.
    #[serde(rename = "system.updated")]
    SystemUpdated(SystemUpdated),
    /// Quick tunnel status changed.
    #[serde(rename = "tunnel.updated")]
    TunnelUpdated(TunnelUpdate),
    /// A new catalog snapshot is available.
    #[serde(rename = "catalog.updated")]
    CatalogUpdated(CatalogUpdated),
    /// Download creation or state transition.
    #[serde(rename = "download.updated")]
    DownloadUpdated(DownloadJob),
    /// Coalesced download byte and speed update.
    #[serde(rename = "download.progress")]
    DownloadProgress(DownloadProgress),
    /// A download was removed.
    #[serde(rename = "download.removed")]
    DownloadRemoved(DownloadRemoved),
    /// A download requires a provider credential.
    #[serde(rename = "token.required")]
    TokenRequired(TokenRequired),
    /// A custom-node job changed state.
    #[serde(rename = "node.job")]
    NodeJob(NodeJobEvent),
    /// A custom-node job item changed state.
    #[serde(rename = "node.item")]
    NodeItem(NodeItemEvent),
    /// A custom-node install log line.
    #[serde(rename = "node.log")]
    NodeLog(NodeLogEvent),
}

/// One WebSocket frame with a per-session cursor.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct WsFrame {
    /// Monotonic cursor within the session.
    pub seq: u64,
    /// Tagged event type and payload.
    #[serde(flatten)]
    pub event: WsEvent,
}

/// Initial state sent on a new WebSocket session.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct Hello {
    /// Manager version.
    pub server_version: String,
    /// Whether the public listener requires authentication.
    pub auth_enabled: bool,
    /// Current runtime state.
    pub runtime: RuntimeStatus,
    /// Next cursor in the shared log buffer.
    pub log_next_seq: u64,
    /// Identifies the manager process that owns these log cursors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub log_epoch: Option<String>,
}

/// Instruction to fetch new snapshots.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct Resync {
    /// Reason a new snapshot is needed.
    pub reason: ResyncReason,
}

/// Reason to reload snapshots.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum ResyncReason {
    /// The session fell behind.
    Overflow,
    /// The server restarted.
    Restart,
}

/// A batch of program log events.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct LogLines {
    /// Log events in ascending sequence order.
    pub lines: Vec<LogLine>,
}

/// Updated fields of the cached system snapshot.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct SystemUpdated {
    /// GPU inventory with VRAM usage.
    pub gpus: Vec<GpuInfo>,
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
    /// Cached PyTorch probe.
    pub torch: TorchProbe,
}

/// Tunnel state for one service port.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct TunnelUpdate {
    /// Service port.
    pub port: u16,
    /// Current tunnel state.
    pub state: TunnelState,
    /// Public URL when the tunnel is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

/// Lifecycle of a Cloudflare quick tunnel.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum TunnelState {
    /// The tunnel is awaiting a public URL.
    Starting,
    /// The tunnel has a public URL.
    Up,
    /// The tunnel is unavailable.
    Down,
}

/// A custom-node job changed state.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct NodeJobEvent {
    /// Job ID.
    pub job_id: String,
    /// Current job state.
    pub status: NodeJobStatus,
    /// Human-readable English status text.
    pub message: String,
    /// Whether ComfyUI was restarted at the end of the job.
    pub restarted: bool,
}

/// A custom-node job item changed state.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct NodeItemEvent {
    /// Job ID.
    pub job_id: String,
    /// Position in the submitted list.
    pub index: u32,
    /// Submitted repository URL.
    pub url: String,
    /// Repository folder name, or null when the URL is invalid.
    pub repository: Option<String>,
    /// Current item state.
    pub status: NodeItemStatus,
    /// Dependency handling, or null until the item is installed.
    pub dependency_method: Option<DependencyMethod>,
    /// Human-readable English status text.
    pub message: String,
}

/// One install log line of a custom-node job item.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct NodeLogEvent {
    /// Job ID.
    pub job_id: String,
    /// Position of the item in the job.
    pub index: u32,
    /// Redacted output line.
    pub line: String,
}
