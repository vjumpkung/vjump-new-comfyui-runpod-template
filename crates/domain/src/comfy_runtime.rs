//! ComfyUI lifecycle, process identity and restart limits (FR-BE-RUN-1..8).

use std::{collections::VecDeque, time::Duration};

/// A Linux PID paired with field 22 of `/proc/<pid>/stat`, in clock ticks since boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessIdentity {
    pid: i32,
    start_time: u64,
}

impl ProcessIdentity {
    /// Rejects PID 1 and the special PID values accepted by Linux signal calls.
    pub const fn new(pid: i32, start_time: u64) -> Option<Self> {
        if pid <= 1 {
            return None;
        }
        Some(Self { pid, start_time })
    }

    /// The positive, validated PID.
    pub const fn pid(self) -> i32 {
        self.pid
    }

    /// The kernel process start time in clock ticks.
    pub const fn start_time(self) -> u64 {
        self.start_time
    }
}

/// Reported lifecycle of ComfyUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeState {
    /// No process is owned and the port did not answer.
    Stopped,
    /// A start was accepted or an adopted process is being checked for readiness.
    Starting,
    /// An owned process reached readiness.
    Running,
    /// A stop was accepted and the owned process group is being terminated.
    Stopping,
    /// The process exited unexpectedly or a lifecycle operation failed.
    Crashed,
    /// The port answers without an owned process.
    External,
}

impl RuntimeState {
    /// Stable state spelling for presenters.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Crashed => "crashed",
            Self::External => "external",
        }
    }

    /// Whether this can be the next state. Repeating a state can update snapshot details.
    pub fn allows(self, next: Self) -> bool {
        use RuntimeState::*;
        self == next
            || matches!(
                (self, next),
                (Stopped, Starting | External)
                    | (Starting, Running | Stopping | Crashed)
                    | (Running, Stopping | Crashed)
                    | (Stopping, Stopped | Crashed)
                    | (Crashed, Starting | Stopping | Stopped | External)
                    | (External, Stopped)
            )
    }
}

/// Reason included in a crashed snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitReason {
    /// The owned process exited unexpectedly.
    Exited,
    /// The readiness deadline expired while the owned process was alive.
    ReadyTimeout,
    /// Launch or recording the process identity failed.
    StartFailed,
    /// Stopping the owned group failed.
    StopFailed,
}

impl ExitReason {
    /// Stable reason spelling for presenters.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Exited => "exited",
            Self::ReadyTimeout => "ready_timeout",
            Self::StartFailed => "start_failed",
            Self::StopFailed => "stop_failed",
        }
    }
}

/// Details available for the last failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeExit {
    /// Exit status when the process returned normally and the status is available.
    pub code: Option<i32>,
    /// Signal number when the process was killed and the status is available.
    pub signal: Option<i32>,
    /// Why the runtime entered `Crashed`.
    pub reason: ExitReason,
}

/// Point-in-time view of the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeStatus {
    /// Current lifecycle state.
    pub state: RuntimeState,
    /// Owned process PID, including a live process that timed out becoming ready.
    pub pid: Option<u32>,
    /// Time this state began, in milliseconds since the Unix epoch.
    pub since_ms: u64,
    /// Failure details when crashed.
    pub last_exit: Option<RuntimeExit>,
    /// Up to 50 redacted lines in chronological order when crashed.
    pub last_lines: Vec<String>,
}

/// Rolling limit of three automatic restart attempts in ten minutes.
#[derive(Default)]
pub struct RestartBudget(VecDeque<Duration>);

impl RestartBudget {
    /// Records an attempt if the budget permits it. `now` is monotonic elapsed time.
    pub fn try_record(&mut self, now: Duration) -> bool {
        const WINDOW: Duration = Duration::from_secs(600);

        while self
            .0
            .front()
            .is_some_and(|t| now.saturating_sub(*t) >= WINDOW)
        {
            self.0.pop_front();
        }
        if self.0.len() == 3 {
            return false;
        }
        self.0.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_rejects_special_signal_targets_and_includes_start_time() {
        for pid in [i32::MIN, -1, 0, 1] {
            assert!(ProcessIdentity::new(pid, 4).is_none());
        }
        assert_ne!(ProcessIdentity::new(2, 4), ProcessIdentity::new(2, 5));
    }

    #[test]
    fn the_oldest_restart_expires_at_the_window_boundary() {
        let mut budget = RestartBudget::default();
        for seconds in [0, 2, 5] {
            assert!(budget.try_record(Duration::from_secs(seconds)));
        }
        assert!(!budget.try_record(Duration::from_secs(599)));
        assert!(budget.try_record(Duration::from_secs(600)));
        assert!(!budget.try_record(Duration::from_secs(601)));
        assert!(budget.try_record(Duration::from_secs(602)));
    }
}
