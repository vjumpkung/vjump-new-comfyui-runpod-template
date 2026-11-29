use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Current lifecycle state of ComfyUI.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct RuntimeStatus {
    /// Lifecycle state.
    pub state: RuntimeState,
    /// Owned process PID, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pid: Option<u32>,
    /// Time this state began in epoch milliseconds.
    pub since_ms: u64,
    /// Most recent failure information.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_exit: Option<RuntimeExit>,
    /// Last redacted log lines for a crash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_lines: Option<Vec<String>>,
}

/// A lifecycle state of ComfyUI.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeState {
    /// No owned or external runtime is running.
    Stopped,
    /// The manager is waiting for readiness.
    Starting,
    /// An owned runtime is ready.
    Running,
    /// The manager is stopping an owned runtime.
    Stopping,
    /// The runtime exited unexpectedly or failed readiness.
    Crashed,
    /// An unowned process answers at the ComfyUI endpoint.
    External,
}

/// Reason for a runtime failure.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct RuntimeExit {
    /// Process exit code when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code: Option<i32>,
    /// Unix signal when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub signal: Option<i32>,
    /// Stable reason code.
    pub reason: String,
}

/// A normalized program log event.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
pub struct LogLine {
    /// Monotonic log cursor.
    pub seq: u64,
    /// Observation time in epoch milliseconds.
    pub ts_ms: u64,
    /// Redacted, normalized text.
    pub text: String,
    /// Whether this event replaces the latest displayed row.
    pub replace_last: bool,
}

/// A page of program log events.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[ts(export)]
pub struct LogsResponse {
    /// Rows in ascending sequence order.
    pub lines: Vec<LogLine>,
    /// Next cursor the log buffer would assign.
    pub next_seq: u64,
    /// Oldest cursor still available.
    pub first_seq: u64,
}
