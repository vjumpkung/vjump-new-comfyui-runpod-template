use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Git and enablement metadata for an installed custom node.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct InstalledNode {
    /// Folder name.
    pub name: String,
    /// Whether ComfyUI loads the folder.
    pub enabled: bool,
    /// Redacted origin URL, when known.
    pub remote: Option<String>,
    /// Checked-out branch, if attached.
    pub branch: Option<String>,
    /// Checked-out Git commit.
    pub commit: Option<String>,
    /// Whether the checkout has local changes.
    pub dirty: bool,
}

/// Lifecycle of a custom-node install job.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum NodeJobStatus {
    /// Waiting for the maintenance gate or an earlier job.
    Queued,
    /// Installing its repositories.
    Running,
    /// No item failed.
    Completed,
    /// At least one item failed and at least one did not.
    Partial,
    /// Every item failed, or the job was interrupted.
    Failed,
}

/// Lifecycle of one repository inside a job.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum NodeItemStatus {
    /// Waiting for its turn.
    Queued,
    /// Cloning or installing dependencies.
    Installing,
    /// Cloned and its dependencies were handled.
    Installed,
    /// The destination folder already existed; nothing changed.
    AlreadyInstalled,
    /// An error stopped the item.
    Failed,
}

/// How the dependencies of an installed repository were handled.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
pub enum DependencyMethod {
    /// The repository has no `install.py` and no `requirements.txt`.
    #[serde(rename = "none")]
    NoDependencies,
    /// `install.py` ran and there is no `requirements.txt`.
    #[serde(rename = "install.py")]
    InstallPy,
    /// `requirements.txt` was installed line by line.
    #[serde(rename = "requirements.txt")]
    RequirementsTxt,
}

/// One repository of a job, with its captured log (LEG-2 `results[]`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct NodeItem {
    /// Position in the submitted list.
    pub index: u32,
    /// Submitted repository URL.
    pub url: String,
    /// Repository folder name, or null when the URL is invalid.
    pub repository: Option<String>,
    /// Current state.
    pub status: NodeItemStatus,
    /// Dependency handling, or null until the item is installed.
    pub dependency_method: Option<DependencyMethod>,
    /// Human-readable English status text.
    pub message: String,
    /// Most recent install log lines, at most 200.
    pub logs: Vec<String>,
}

/// A custom-node install job with every item's log (LEG-2 response, `GET /nodes/jobs/{id}`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct NodeJob {
    /// 32 lowercase hexadecimal characters.
    pub job_id: String,
    /// Current state.
    pub status: NodeJobStatus,
    /// Human-readable English status text.
    pub message: String,
    /// Whether ComfyUI was restarted at the end of the job.
    pub restarted: bool,
    /// Creation time in epoch milliseconds (legacy field name).
    pub created_at: u64,
    /// One entry per submitted URL, in order.
    pub results: Vec<NodeItem>,
}

/// A [`NodeItem`] without its log (LEG-3 list entries).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct NodeItemSummary {
    /// Position in the submitted list.
    pub index: u32,
    /// Submitted repository URL.
    pub url: String,
    /// Repository folder name, or null when the URL is invalid.
    pub repository: Option<String>,
    /// Current state.
    pub status: NodeItemStatus,
    /// Dependency handling, or null until the item is installed.
    pub dependency_method: Option<DependencyMethod>,
    /// Human-readable English status text.
    pub message: String,
}

/// A [`NodeJob`] whose items carry no log (`GET /nodes/jobs`, LEG-3 list).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct NodeJobSummary {
    /// 32 lowercase hexadecimal characters.
    pub job_id: String,
    /// Current state.
    pub status: NodeJobStatus,
    /// Human-readable English status text.
    pub message: String,
    /// Whether ComfyUI was restarted at the end of the job.
    pub restarted: bool,
    /// Creation time in epoch milliseconds (legacy field name).
    pub created_at: u64,
    /// One entry per submitted URL, in order.
    pub results: Vec<NodeItemSummary>,
}

/// Body of `POST /api/v1/nodes/jobs`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct CreateNodeJobRequest {
    /// Repository URLs, 1 to 100.
    pub urls: Vec<String>,
}
