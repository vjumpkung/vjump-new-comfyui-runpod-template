//! ComfyUI lifecycle orchestration over process, health, clock and status ports.

use std::{fmt, future::Future, time::Duration};

use domain::comfy_runtime::{
    ExitReason, ProcessIdentity, RestartBudget, RuntimeExit, RuntimeState, RuntimeStatus,
};

/// A manual runtime command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeAction {
    /// Launch ComfyUI.
    Start,
    /// Stop the owned process group.
    Stop,
    /// Stop and launch using the same maintenance permit.
    Restart,
}

/// Why a runtime action could not be accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionError {
    /// Maintenance is already running or the action conflicts with the lifecycle.
    Busy,
    /// The listener belongs to a process outside the manager's ownership.
    ExternalRuntime,
    /// Process or port state could not be established safely.
    Internal,
}

impl ActionError {
    /// Stable API error code.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::ExternalRuntime => "external_runtime",
            Self::Internal => "internal",
        }
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Busy => "ComfyUI cannot accept this action while maintenance is active or a process is already owned",
            Self::ExternalRuntime => "ComfyUI's port is in use by an external process",
            Self::Internal => "The manager could not determine whether the action is safe",
        })
    }
}

impl std::error::Error for ActionError {}

/// Both clock readings used by the supervisor.
pub struct RuntimeTime {
    /// Monotonic time since the adapter was initialized.
    pub elapsed: Duration,
    /// Epoch time for published snapshots.
    pub unix_ms: u64,
}

/// Observation of the process the adapter started or adopted.
pub enum ProcessState {
    /// The process identity is still alive.
    Alive,
    /// The process has exited. Either detail can be unknown after adoption.
    Exited {
        /// Normal exit code.
        code: Option<i32>,
        /// Fatal signal number.
        signal: Option<i32>,
    },
}

/// A process or port operation failed. Adapters keep the underlying detail in their logs.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeIoError;

/// Effects used by the runtime use case.
pub trait RuntimeIo: Send + Sync {
    /// Sample the monotonic clock and the wall clock.
    fn now(&self) -> RuntimeTime;
    /// Check whether a listener accepts TCP connections on the ComfyUI port.
    fn port_open(&self) -> impl Future<Output = Result<bool, RuntimeIoError>> + Send;
    /// Check whether `/system_stats` returns HTTP 200.
    fn ready(&self, timeout: Duration) -> impl Future<Output = bool> + Send;
    /// Launch a detached process group and persist its identity before returning.
    fn launch(&mut self) -> impl Future<Output = Result<ProcessIdentity, RuntimeIoError>> + Send;
    /// Check the owned process. On known exit the adapter relinquishes ownership.
    fn inspect(&mut self) -> Result<ProcessState, RuntimeIoError>;
    /// Stop the owned group and release its identity on success.
    fn stop(&mut self) -> impl Future<Output = Result<(), RuntimeIoError>> + Send;
    /// Read recent log lines with credentials already redacted.
    fn last_lines(&self) -> Vec<String>;
    /// Publish the latest status, including every state transition.
    fn publish(&self, status: &RuntimeStatus);
}

/// Work accepted under the maintenance permit.
#[derive(Debug, PartialEq, Eq)]
pub struct AcceptedAction(Option<RuntimeAction>);

/// ComfyUI use case. The caller serializes access and holds the maintenance permit from
/// `plan` or `plan_automatic_restart` through `execute`.
pub struct Supervisor<I> {
    io: I,
    status: RuntimeStatus,
    owned: Option<ProcessIdentity>,
    ready_timeout: Duration,
    ready_since: Duration,
    autorestart: bool,
    restart_pending: bool,
    restart_budget: RestartBudget,
}

impl<I: RuntimeIo> Supervisor<I> {
    /// Initialize from the adapter's adoption result and check for an external listener.
    pub async fn new(
        io: I,
        adopted: Option<ProcessIdentity>,
        ready_timeout: Duration,
        autorestart: bool,
    ) -> Result<Self, RuntimeIoError> {
        let now = io.now();
        let mut supervisor = Self {
            io,
            status: RuntimeStatus {
                state: RuntimeState::Stopped,
                pid: None,
                since_ms: now.unix_ms,
                last_exit: None,
                last_lines: Vec::new(),
            },
            owned: adopted,
            ready_timeout,
            ready_since: now.elapsed,
            autorestart,
            restart_pending: false,
            restart_budget: RestartBudget::default(),
        };
        if adopted.is_some() {
            supervisor.set_status(RuntimeState::Starting, None);
        } else if supervisor.io.port_open().await? {
            supervisor.set_status(RuntimeState::External, None);
        } else {
            supervisor.io.publish(&supervisor.status);
        }
        Ok(supervisor)
    }

    /// Current status inside the supervisor's execution lock.
    pub fn status(&self) -> &RuntimeStatus {
        &self.status
    }

    /// Decide a manual action and publish the accepted status before running its effects.
    pub async fn plan(&mut self, action: RuntimeAction) -> Result<AcceptedAction, ActionError> {
        self.inspect_owned().map_err(|_| ActionError::Internal)?;
        self.check_external()
            .await
            .map_err(|_| ActionError::Internal)?;
        if self.status.state == RuntimeState::External {
            return Err(ActionError::ExternalRuntime);
        }

        let (work, next) = match (action, self.owned, self.status.state) {
            (RuntimeAction::Stop, None, _) => (None, RuntimeState::Stopped),
            (RuntimeAction::Stop, Some(_), _) => (Some(action), RuntimeState::Stopping),
            (RuntimeAction::Restart, Some(_), RuntimeState::Starting | RuntimeState::Running) => {
                (Some(action), RuntimeState::Stopping)
            }
            (_, None, _) => (Some(RuntimeAction::Start), RuntimeState::Starting),
            _ => return Err(ActionError::Busy),
        };
        self.restart_pending = false;
        self.set_status(next, None);
        Ok(AcceptedAction(work))
    }

    /// Plan a restart after an unexpected exit, once the same maintenance permit is available.
    pub async fn plan_automatic_restart(
        &mut self,
    ) -> Result<Option<AcceptedAction>, RuntimeIoError> {
        if !self.restart_pending {
            return Ok(None);
        }
        self.check_external().await?;
        self.restart_pending = false;
        if self.status.state != RuntimeState::Crashed
            || !self.restart_budget.try_record(self.io.now().elapsed)
        {
            return Ok(None);
        }
        self.set_status(RuntimeState::Starting, None);
        Ok(Some(AcceptedAction(Some(RuntimeAction::Start))))
    }

    /// Run the accepted effects under the maintenance permit. Readiness is monitored separately.
    pub async fn execute(&mut self, accepted: AcceptedAction) {
        let Some(action) = accepted.0 else { return };
        if matches!(action, RuntimeAction::Stop | RuntimeAction::Restart) {
            if self.io.stop().await.is_err() {
                self.crash(ExitReason::StopFailed, None, None);
                return;
            }
            self.owned = None;
            self.set_status(RuntimeState::Stopped, None);
            if action == RuntimeAction::Stop {
                return;
            }
            // Restart can take ten seconds to stop. Check the port again before replacing it.
            match self.check_external().await {
                Ok(()) if self.status.state == RuntimeState::Stopped => {}
                Ok(()) => return,
                Err(_) => {
                    self.set_status(RuntimeState::Starting, None);
                    self.crash(ExitReason::StartFailed, None, None);
                    return;
                }
            }
            self.set_status(RuntimeState::Starting, None);
        }
        match self.io.launch().await {
            Ok(identity) => {
                self.owned = Some(identity);
                self.ready_since = self.io.now().elapsed;
                self.set_status(RuntimeState::Starting, None);
            }
            Err(_) => self.crash(ExitReason::StartFailed, None, None),
        }
    }

    /// Check liveness and the port, and report whether an automatic restart is pending.
    pub async fn monitor(&mut self) -> Result<bool, RuntimeIoError> {
        self.inspect_owned()?;
        if self.status.state == RuntimeState::Starting {
            let remaining = self.ready_remaining();
            let ready = !remaining.is_zero() && self.io.ready(remaining).await;
            self.inspect_owned()?;
            if self.status.state == RuntimeState::Starting {
                if self.ready_remaining().is_zero() {
                    self.crash(ExitReason::ReadyTimeout, None, None);
                } else if ready {
                    self.set_status(RuntimeState::Running, None);
                }
            }
        } else if self.owned.is_some() {
            self.io.port_open().await?;
        } else {
            self.check_external().await?;
        }
        Ok(self.restart_pending)
    }

    fn ready_remaining(&self) -> Duration {
        self.ready_timeout
            .saturating_sub(self.io.now().elapsed.saturating_sub(self.ready_since))
    }

    fn inspect_owned(&mut self) -> Result<(), RuntimeIoError> {
        if self.owned.is_some()
            && let ProcessState::Exited { code, signal } = self.io.inspect()?
        {
            self.owned = None;
            self.restart_pending = self.autorestart
                && self.status.last_exit.as_ref().map(|exit| exit.reason)
                    != Some(ExitReason::StopFailed);
            self.crash(ExitReason::Exited, code, signal);
        }
        Ok(())
    }

    async fn check_external(&mut self) -> Result<(), RuntimeIoError> {
        if self.owned.is_none() {
            if self.io.port_open().await? {
                self.restart_pending = false;
                self.set_status(RuntimeState::External, None);
            } else if self.status.state == RuntimeState::External {
                self.set_status(RuntimeState::Stopped, None);
            }
        }
        Ok(())
    }

    fn crash(&mut self, reason: ExitReason, code: Option<i32>, signal: Option<i32>) {
        self.set_status(
            RuntimeState::Crashed,
            Some(RuntimeExit {
                reason,
                code,
                signal,
            }),
        );
    }

    fn set_status(&mut self, state: RuntimeState, last_exit: Option<RuntimeExit>) {
        let previous = &self.status;
        debug_assert!(previous.state.allows(state));
        let pid = self.owned.map(|identity| identity.pid().cast_unsigned());
        if previous.state == state && previous.pid == pid && previous.last_exit == last_exit {
            return;
        }
        let last_lines = last_exit.as_ref().map_or_else(Vec::new, |_| {
            let mut lines = self.io.last_lines();
            lines.drain(..lines.len().saturating_sub(50));
            lines
        });
        self.status = RuntimeStatus {
            state,
            pid,
            since_ms: if previous.state == state {
                previous.since_ms
            } else {
                self.io.now().unix_ms
            },
            last_exit,
            last_lines,
        };
        self.io.publish(&self.status);
    }
}

#[cfg(test)]
mod tests {
    use std::task::{Context, Poll, Waker};

    use super::*;

    #[derive(Default)]
    struct Fixture {
        now: Duration,
        port_open: bool,
        ready: bool,
        exited: Option<i32>,
        launches: u32,
        stops: u32,
    }

    impl RuntimeIo for Fixture {
        fn now(&self) -> RuntimeTime {
            RuntimeTime {
                elapsed: self.now,
                unix_ms: self.now.as_millis().try_into().unwrap(),
            }
        }

        async fn port_open(&self) -> Result<bool, RuntimeIoError> {
            Ok(self.port_open)
        }

        async fn ready(&self, _timeout: Duration) -> bool {
            self.ready
        }

        async fn launch(&mut self) -> Result<ProcessIdentity, RuntimeIoError> {
            self.launches += 1;
            Ok(ProcessIdentity::new(42, self.launches.into()).unwrap())
        }

        fn inspect(&mut self) -> Result<ProcessState, RuntimeIoError> {
            Ok(match self.exited.take() {
                Some(code) => ProcessState::Exited {
                    code: Some(code),
                    signal: None,
                },
                None => ProcessState::Alive,
            })
        }

        async fn stop(&mut self) -> Result<(), RuntimeIoError> {
            self.stops += 1;
            Ok(())
        }

        fn last_lines(&self) -> Vec<String> {
            (0..70).map(|line| format!("line {line}")).collect()
        }

        fn publish(&self, _: &RuntimeStatus) {}
    }

    fn run<F: Future>(future: F) -> F::Output {
        match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("fixture effects are immediately ready"),
        }
    }

    fn supervisor(autorestart: bool) -> Supervisor<Fixture> {
        run(Supervisor::new(
            Fixture::default(),
            None,
            Duration::from_secs(2),
            autorestart,
        ))
        .unwrap()
    }

    fn start(supervisor: &mut Supervisor<Fixture>) {
        let plan = run(supervisor.plan(RuntimeAction::Start)).unwrap();
        assert_eq!(supervisor.status().state, RuntimeState::Starting);
        assert_eq!(supervisor.status().pid, None);
        run(supervisor.execute(plan));
        assert_eq!(supervisor.status().pid, Some(42));
    }

    #[test]
    fn readiness_timeout_keeps_ownership_and_allows_an_explicit_stop() {
        let mut supervisor = supervisor(true);
        start(&mut supervisor);
        supervisor.io.now = Duration::from_secs(2);
        assert!(!run(supervisor.monitor()).unwrap());
        assert_eq!(supervisor.status().pid, Some(42));
        assert_eq!(
            supervisor.status().last_exit.as_ref().unwrap().reason,
            ExitReason::ReadyTimeout
        );
        assert_eq!(
            run(supervisor.plan(RuntimeAction::Start)),
            Err(ActionError::Busy)
        );
        assert_eq!(
            run(supervisor.plan(RuntimeAction::Restart)),
            Err(ActionError::Busy)
        );
        assert_eq!(supervisor.io.stops, 0);

        let plan = run(supervisor.plan(RuntimeAction::Stop)).unwrap();
        assert_eq!(supervisor.status().state, RuntimeState::Stopping);
        run(supervisor.execute(plan));
        assert_eq!(supervisor.status().state, RuntimeState::Stopped);
        assert_eq!(supervisor.io.stops, 1);
    }

    #[test]
    fn a_crash_preserves_details_and_attempts_only_three_restarts() {
        let mut supervisor = supervisor(true);
        start(&mut supervisor);
        supervisor.io.ready = true;
        for restart in 0..=3 {
            assert!(!run(supervisor.monitor()).unwrap());
            assert_eq!(supervisor.status().state, RuntimeState::Running);
            supervisor.io.now += Duration::from_secs(5);
            supervisor.io.exited = Some(42);
            assert!(run(supervisor.monitor()).unwrap());
            assert_eq!(supervisor.status().state, RuntimeState::Crashed);
            assert_eq!(
                supervisor.status().last_exit.as_ref().unwrap().code,
                Some(42)
            );
            assert_eq!(supervisor.status().last_lines.len(), 50);
            assert_eq!(supervisor.status().last_lines[0], "line 20");
            let plan = run(supervisor.plan_automatic_restart()).unwrap();
            if restart < 3 {
                run(supervisor.execute(plan.unwrap()));
            } else {
                assert!(plan.is_none());
            }
        }
        assert_eq!(supervisor.io.launches, 4);
    }

    #[test]
    fn manual_actions_recheck_external_ownership() {
        let mut supervisor = supervisor(false);
        supervisor.io.port_open = true;
        for action in [
            RuntimeAction::Start,
            RuntimeAction::Stop,
            RuntimeAction::Restart,
        ] {
            assert_eq!(
                run(supervisor.plan(action)),
                Err(ActionError::ExternalRuntime)
            );
        }
        assert_eq!(supervisor.status().state, RuntimeState::External);
        assert_eq!(supervisor.io.launches, 0);
        assert_eq!(supervisor.io.stops, 0);
        supervisor.io.port_open = false;
        start(&mut supervisor);
    }
}
