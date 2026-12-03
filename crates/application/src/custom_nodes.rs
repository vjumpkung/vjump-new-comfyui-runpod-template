//! Runs a custom-node install job: clones each repository, installs its dependencies without
//! touching the protected packages, and restarts ComfyUI once at the end when something was
//! installed (FR-BE-NODE-3 to FR-BE-NODE-6).

use std::sync::{Mutex, PoisonError};

use domain::custom_nodes::{
    DependencyMethod, NodeInstallJob, NodeItemStatus, NodeJobError, ProtectedPackages, RepoUrl,
    RepoUrlError, RequirementEntry, RestartOutcome, summarize_requirements,
};

use crate::acquisition::PortFuture;

/// Receives one output line of an adapter step. Adapters redact lines before calling it.
pub type LogSink<'a> = &'a (dyn Fn(String) + Send + Sync);

/// A step finished successfully.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepOk {
    /// How long the step took, measured by the adapter.
    pub elapsed_ms: u64,
}

/// A step failed. The message is already redacted by the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepError {
    /// What went wrong, safe to show.
    pub message: String,
    /// How long the step ran before failing; `0` when the adapter did not time it.
    pub elapsed_ms: u64,
}

impl StepError {
    /// An untimed failure.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            elapsed_ms: 0,
        }
    }
}

/// What [`NodeWorkspace::prepare`] found at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prepared {
    /// The folder already exists; nothing may change.
    AlreadyInstalled,
    /// The folder did not exist and was created empty by this call.
    Created,
}

/// The requirements of one repository after its `-r` includes were resolved.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResolvedRequirements {
    /// Entries in file order, each with the directory of the file that holds it, relative to
    /// the repository root (empty for the root). Only `Spec`, `Editable`, `Constraint` and
    /// `Global` entries appear: includes are resolved and warnings are in `warnings`.
    /// `Constraint` paths are absolute unless they are http(s) URLs.
    pub entries: Vec<(String, RequirementEntry)>,
    /// Lines the parser or the include resolution ignored, ready to log.
    pub warnings: Vec<String>,
}

/// One `uv pip install` run for one requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallLine {
    /// Directory to run in, relative to the repository root (empty for the root).
    pub cwd: String,
    /// Protected packages pinned at their installed versions, as `(name, version)`. The
    /// adapter writes them to a temporary constraints file when there are any.
    pub pins: Vec<(String, String)>,
    /// User constraints files or URLs, each passed as `-c`.
    pub constraints: Vec<String>,
    /// Other options applied to every install, such as `--index-url X`.
    pub globals: Vec<String>,
    /// The requirement itself: `["name>=1"]` or `["-e", "target"]`.
    pub args: Vec<String>,
}

/// The `custom_nodes` folder and the fixed git, python and uv command forms (NFR-SEC-8).
pub trait NodeWorkspace: Send + Sync {
    /// Creates the empty destination folder, or reports that it already exists. Never
    /// follows a symlink at the destination.
    fn prepare<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<Prepared, StepError>>;

    /// `git clone --depth=1 --single-branch --no-tags -- <url> <custom_nodes>/<repo>`.
    fn clone_repo<'a>(
        &'a self,
        url: &'a str,
        repo: &'a str,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>>;

    /// Whether `name` (`install.py` or `requirements.txt`) is a file at the repository root.
    fn has_root_file<'a>(&'a self, repo: &'a str, name: &'a str) -> PortFuture<'a, bool>;

    /// Runs the repository's root `install.py` with the ComfyUI interpreter.
    fn run_install_py<'a>(
        &'a self,
        repo: &'a str,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>>;

    /// Parses the root `requirements.txt` and resolves its includes.
    fn read_requirements<'a>(
        &'a self,
        repo: &'a str,
    ) -> PortFuture<'a, Result<ResolvedRequirements, StepError>>;

    /// `uv pip list --format json`, reduced to the installed versions of `names` as
    /// normalized `(name, version)` pairs. Names that are not installed are left out.
    fn installed_versions<'a>(
        &'a self,
        repo: &'a str,
        names: &'a [&'a str],
    ) -> PortFuture<'a, Result<Vec<(String, String)>, StepError>>;

    /// `uv pip install` for one requirement.
    fn install_line<'a>(
        &'a self,
        repo: &'a str,
        line: InstallLine,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>>;

    /// Removes the repository folder. A missing folder is success; a symlink is refused.
    fn remove<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<(), StepError>>;
}

/// Persistence and event delivery for a running job.
pub trait NodeJobStore: Send + Sync {
    /// Stores the job and publishes one `node.item` per `changed` item position, then one
    /// `node.job`.
    fn save<'a>(&'a self, job: &'a NodeInstallJob, changed: &'a [u32]) -> PortFuture<'a, ()>;

    /// Publishes one `node.log` line and updates the live copy of the job. It must not block
    /// and writes nothing to disk.
    fn log(&self, job_id: &str, index: u32, line: &str);
}

/// The maintenance gate that serializes node jobs with runtime start, stop and restart.
pub trait MaintenanceGate: Send + Sync {
    /// Waits for the gate. Dropping the session releases it.
    fn acquire(&self) -> PortFuture<'_, Box<dyn MaintenanceSession>>;
}

/// Exclusive hold on the maintenance gate.
pub trait MaintenanceSession: Send {
    /// Whether ComfyUI is running under the manager.
    fn is_running(&self) -> bool;

    /// Stops ComfyUI and launches its replacement under the gate. Consumes the session and
    /// completes when the replacement has launched or the restart has failed.
    fn restart(self: Box<Self>) -> PortFuture<'static, Result<(), String>>;
}

/// Runs one queued [`NodeInstallJob`] from start to finish and returns it finished.
pub struct RunNodeJob<'a> {
    workspace: &'a dyn NodeWorkspace,
    store: &'a dyn NodeJobStore,
    gate: &'a dyn MaintenanceGate,
}

impl<'a> RunNodeJob<'a> {
    /// Wires the ports.
    pub fn new(
        workspace: &'a dyn NodeWorkspace,
        store: &'a dyn NodeJobStore,
        gate: &'a dyn MaintenanceGate,
    ) -> Self {
        Self {
            workspace,
            store,
            gate,
        }
    }

    /// Runs `job`, which must be `queued`; any other job is returned unchanged.
    ///
    /// The job waits for the maintenance gate while it stays `queued`, then installs its items
    /// in order and saves after every item. When no restart is needed the session is dropped,
    /// which releases the gate, before the terminal status is saved. When a restart is needed
    /// the session is consumed by it and the gate stays held until the restart completes, which
    /// may be after the terminal status is saved.
    pub async fn execute(&self, mut job: NodeInstallJob) -> NodeInstallJob {
        let session = self.gate.acquire().await;
        if job.start().is_err() {
            return job;
        }
        self.store.save(&job, &[]).await;

        let items: Vec<(u32, Result<RepoUrl, RepoUrlError>)> = job
            .items()
            .iter()
            .map(|item| {
                let repo = item.repo().cloned().map_err(RepoUrlError::clone);
                (item.index(), repo)
            })
            .collect();
        for (index, repo) in items {
            self.run_item(&mut job, index, repo).await;
        }

        let installed_any = job
            .items()
            .iter()
            .any(|item| item.status() == NodeItemStatus::Installed);
        let restart = if installed_any && session.is_running() {
            match session.restart().await {
                Ok(()) => RestartOutcome::Restarted,
                Err(message) => RestartOutcome::Failed(message),
            }
        } else {
            drop(session);
            RestartOutcome::NotNeeded
        };
        valid(job.finish(restart));
        self.store.save(&job, &[]).await;
        job
    }

    async fn run_item(
        &self,
        job: &mut NodeInstallJob,
        index: u32,
        repo: Result<RepoUrl, RepoUrlError>,
    ) {
        valid(job.item_installing(index));
        let repo_url = match repo {
            Ok(repo_url) => repo_url,
            Err(error) => {
                valid(job.item_failed(index, error.to_string()));
                self.store.save(job, &[index]).await;
                return;
            }
        };
        let repo = repo_url.repository().as_str();
        if repo_url.is_insecure() {
            self.emit(
                job,
                index,
                format!(
                    "Warning: {} uses http://; prefer https://.",
                    repo_url.as_str()
                ),
            );
        }

        match self.workspace.prepare(repo).await {
            Ok(Prepared::AlreadyInstalled) => {
                valid(job.item_already_installed(index));
                self.store.save(job, &[index]).await;
                return;
            }
            Ok(Prepared::Created) => {
                valid(job.item_mark_created_dir(index));
                self.store.save(job, &[index]).await;
            }
            Err(error) => {
                valid(job.item_failed(index, error.message));
                self.store.save(job, &[index]).await;
                return;
            }
        }

        match self.install(job, index, repo_url.as_str(), repo).await {
            Ok((method, failed_lines)) => {
                valid(job.item_installed(index, method, &failed_lines));
            }
            Err(message) => {
                valid(job.item_failed(index, message));
                match self.workspace.remove(repo).await {
                    Ok(()) => valid(job.item_clear_created_dir(index)),
                    Err(error) => self.emit(
                        job,
                        index,
                        format!("Could not remove {repo}: {}", error.message),
                    ),
                }
            }
        }
        self.store.save(job, &[index]).await;
    }

    /// Clones the repository and installs its dependencies. `Err` is the item's failure text.
    async fn install(
        &self,
        job: &mut NodeInstallJob,
        index: u32,
        url: &str,
        repo: &str,
    ) -> Result<(DependencyMethod, Vec<String>), String> {
        self.emit(job, index, format!("Cloning {url}"));
        let step = StepLog::new(self.store, job, index);
        let sink = step.sink();
        let cloned = self.workspace.clone_repo(url, repo, &sink).await;
        step.finish(job);
        cloned.map_err(|error| error.message)?;

        let step = StepLog::new(self.store, job, index);
        let sink = step.sink();
        let result = InstallNodeDependencies::new(self.workspace)
            .execute(repo, &sink)
            .await;
        step.finish(job);
        result
    }

    /// Logs a line written by this use case itself.
    fn emit(&self, job: &mut NodeInstallJob, index: u32, line: impl Into<String>) {
        let line = line.into();
        self.store.log(job.id(), index, &line);
        valid(job.push_log(index, line));
    }
}

/// Installs a node's dependencies from its repository folder (FR-BE-NODE-4/9).
pub struct InstallNodeDependencies<'a> {
    workspace: &'a dyn NodeWorkspace,
}

impl<'a> InstallNodeDependencies<'a> {
    /// Wires the tool adapter for the repository.
    pub fn new(workspace: &'a dyn NodeWorkspace) -> Self {
        Self { workspace }
    }

    /// Runs install.py and requirements.txt in order, preserving protected packages.
    /// Returns the dependency method and any individual requirement lines that failed.
    pub async fn execute(
        &self,
        repo: &str,
        log: LogSink<'_>,
    ) -> Result<(DependencyMethod, Vec<String>), String> {
        let mut method = DependencyMethod::NoDependencies;
        if self.workspace.has_root_file(repo, "install.py").await {
            log("Running install.py".to_owned());
            let ran = self.workspace.run_install_py(repo, log).await;
            ran.map_err(|error| error.message)?;
            method = DependencyMethod::InstallPy;
        }

        if !self.workspace.has_root_file(repo, "requirements.txt").await {
            return Ok((method, Vec::new()));
        }
        let failed_lines = self.install_requirements(repo, log).await?;
        Ok((DependencyMethod::RequirementsTxt, failed_lines))
    }

    /// Installs `requirements.txt` line by line. Returns the lines that failed.
    async fn install_requirements(
        &self,
        repo: &str,
        log: LogSink<'_>,
    ) -> Result<Vec<String>, String> {
        let resolved = self
            .workspace
            .read_requirements(repo)
            .await
            .map_err(|error| error.message)?;
        let requirements: Vec<(&str, &RequirementEntry)> = resolved
            .entries
            .iter()
            .filter(|(_, entry)| entry.line().is_some())
            .map(|(cwd, entry)| (cwd.as_str(), entry))
            .collect();
        let total = requirements.len();
        let installable = requirements
            .iter()
            .filter(|(_, entry)| entry.protected_name().is_none())
            .count();
        let options = shared_options(&resolved.entries);

        log(format!(
            "Found requirements.txt at requirements.txt ({total} requirement(s))"
        ));
        for warning in &resolved.warnings {
            log(warning.clone());
        }
        if !options.is_empty() {
            let joined = options
                .iter()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            log(format!(
                "Requirements options applied to every install: {joined}"
            ));
        }
        log(format!(
            "Protected packages (never installed or changed): {}",
            ProtectedPackages::NAMES.join(", ")
        ));

        let mut versions: Option<Vec<(String, String)>> = None;
        if installable == 0 {
            log("Nothing to install from requirements.txt.".to_owned());
        } else {
            log("Reading installed versions: uv pip list --format json".to_owned());
            let mut found = self
                .workspace
                .installed_versions(repo, &ProtectedPackages::NAMES)
                .await
                .map_err(|error| {
                    format!(
                        "Could not read installed package versions: {}",
                        error.message
                    )
                })?;
            found.sort();
            let pinned = if found.is_empty() {
                "none installed".to_owned()
            } else {
                found
                    .iter()
                    .map(|(name, version)| format!("{name}=={version}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            log(format!("Pinned protected versions: {pinned}"));
            versions = Some(found);
        }
        let pins = versions.clone().unwrap_or_default();
        let (constraints, globals) = split_options(&options);

        let mut installed = 0_usize;
        let mut skipped = 0_usize;
        let mut failed: Vec<String> = Vec::new();
        let mut elapsed_ms = 0_u64;
        for (position, (cwd, entry)) in requirements.iter().enumerate() {
            let prefix = format!("[{}/{total}]", position + 1);
            let line = entry.line().unwrap_or_default();

            if let Some(name) = entry.protected_name() {
                skipped += 1;
                let reason = match &versions {
                    None => "protected".to_owned(),
                    Some(found) => match found.iter().find(|(found_name, _)| found_name == name) {
                        Some((_, version)) => format!("protected, installed {name}=={version}"),
                        None => "protected, not installed".to_owned(),
                    },
                };
                log(format!("{prefix} SKIPPED {line} ({reason})"));
                continue;
            }

            // A deprecated package is installed as its replacement, without version, extras or
            // markers, and is reported under the replacement's name (D-63).
            let (line, args) = match entry.replacement() {
                Some(replacement) => {
                    log(format!(
                        "{prefix} REPLACED {line} with {} ({} is deprecated)",
                        replacement.replacement, replacement.deprecated
                    ));
                    (
                        replacement.replacement.to_owned(),
                        vec![replacement.replacement.to_owned()],
                    )
                }
                None => (line, entry.install_args().unwrap_or_default()),
            };

            log(format!("{prefix} Installing {line}"));
            let install = InstallLine {
                cwd: (*cwd).to_owned(),
                pins: pins.clone(),
                constraints: constraints.clone(),
                globals: globals.clone(),
                args,
            };
            let result = self.workspace.install_line(repo, install, log).await;
            match result {
                Ok(done) => {
                    installed += 1;
                    elapsed_ms += done.elapsed_ms;
                    log(format!("{prefix} OK {line} ({})", seconds(done.elapsed_ms)));
                }
                Err(error) => {
                    elapsed_ms += error.elapsed_ms;
                    let reason = error.message.lines().next().unwrap_or_default();
                    log(format!(
                        "{prefix} FAILED {line}: {reason} ({})",
                        seconds(error.elapsed_ms)
                    ));
                    failed.push(line);
                }
            }
        }
        log(format!(
            "Dependencies finished in {}: {installed} installed, {skipped} skipped \
                 (protected), {} failed",
            seconds(elapsed_ms),
            failed.len()
        ));

        if installable > 0 && installed == 0 {
            return Err(format!(
                "Could not install any requirements from requirements.txt: {}",
                summarize_requirements(&failed)
            ));
        }
        Ok(failed)
    }
}

/// Output lines of one adapter step: streamed to the store as they arrive and kept to be added
/// to the job once the step is over.
struct StepLog<'s> {
    store: &'s dyn NodeJobStore,
    job_id: String,
    index: u32,
    lines: Mutex<std::collections::VecDeque<String>>,
}

impl<'s> StepLog<'s> {
    fn new(store: &'s dyn NodeJobStore, job: &NodeInstallJob, index: u32) -> Self {
        Self {
            store,
            job_id: job.id().to_owned(),
            index,
            lines: Mutex::default(),
        }
    }

    fn sink(&self) -> impl Fn(String) + Send + Sync + '_ {
        |line| {
            self.store.log(&self.job_id, self.index, &line);
            let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
            if lines.len() == domain::custom_nodes::MAX_LOG_LINES {
                lines.pop_front();
            }
            lines.push_back(line);
        }
    }

    /// Adds the collected lines to the job's item.
    fn finish(&self, job: &mut NodeInstallJob) {
        let lines = std::mem::take(&mut *self.lines.lock().unwrap_or_else(PoisonError::into_inner));
        for line in lines {
            valid(job.push_log(self.index, line));
        }
    }
}

/// The use case drives every transition in a valid order, so a refusal is a bug here and not a
/// runtime condition.
fn valid<T>(result: Result<T, NodeJobError>) -> T {
    result.unwrap_or_else(|error| panic!("invalid custom-node job operation: {error}"))
}

/// `Constraint` and `Global` entries as option groups, each group once, in file order.
fn shared_options(entries: &[(String, RequirementEntry)]) -> Vec<Vec<String>> {
    let mut options: Vec<Vec<String>> = Vec::new();
    for (_, entry) in entries {
        let group = match entry {
            RequirementEntry::Constraint(path) => vec!["--constraint".to_owned(), path.clone()],
            RequirementEntry::Global(args) => args.clone(),
            _ => continue,
        };
        if !options.contains(&group) {
            options.push(group);
        }
    }
    options
}

/// Splits option groups into the `-c` values and the remaining arguments.
fn split_options(options: &[Vec<String>]) -> (Vec<String>, Vec<String>) {
    let mut constraints = Vec::new();
    let mut globals = Vec::new();
    for group in options {
        match group.as_slice() {
            [flag, path] if flag == "--constraint" => constraints.push(path.clone()),
            _ => globals.extend(group.iter().cloned()),
        }
    }
    (constraints, globals)
}

/// `1.5s`: milliseconds rounded to tenths of a second.
fn seconds(elapsed_ms: u64) -> String {
    let tenths = elapsed_ms.saturating_add(50) / 100;
    format!("{}.{}s", tenths / 10, tenths % 10)
}
#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, HashSet},
        future::Future,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        task::{Context, Poll, Waker},
    };

    use domain::custom_nodes::NodeJobStatus;

    use super::*;

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..1000 {
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return value;
            }
        }
        panic!("the fake ports always complete at once");
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|text| (*text).to_owned()).collect()
    }

    // --- fakes ---

    #[derive(Default)]
    struct Script {
        already: HashSet<String>,
        prepare_error: HashMap<String, String>,
        clone_error: HashMap<String, String>,
        files: HashMap<String, Vec<&'static str>>,
        install_py_error: HashMap<String, String>,
        requirements: HashMap<String, Result<ResolvedRequirements, String>>,
        versions: Vec<(String, String)>,
        versions_error: Option<String>,
        install_errors: HashMap<String, String>,
        remove_error: Option<String>,
        install_elapsed_ms: u64,
        failure_elapsed_ms: u64,
    }

    struct FakeWorkspace {
        script: Script,
        calls: Mutex<Vec<String>>,
        installs: Mutex<Vec<(String, InstallLine)>>,
    }

    impl FakeWorkspace {
        fn new(script: Script) -> Self {
            Self {
                script,
                calls: Mutex::new(Vec::new()),
                installs: Mutex::new(Vec::new()),
            }
        }

        fn record(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }
    }

    impl NodeWorkspace for FakeWorkspace {
        fn prepare<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<Prepared, StepError>> {
            Box::pin(async move {
                self.record(format!("prepare:{repo}"));
                if let Some(message) = self.script.prepare_error.get(repo) {
                    return Err(StepError::new(message.clone()));
                }
                Ok(if self.script.already.contains(repo) {
                    Prepared::AlreadyInstalled
                } else {
                    Prepared::Created
                })
            })
        }

        fn clone_repo<'a>(
            &'a self,
            url: &'a str,
            repo: &'a str,
            log: LogSink<'a>,
        ) -> PortFuture<'a, Result<StepOk, StepError>> {
            Box::pin(async move {
                self.record(format!("clone:{url}:{repo}"));
                log(format!("git: cloning {repo}"));
                match self.script.clone_error.get(repo) {
                    Some(message) => Err(StepError::new(message.clone())),
                    None => Ok(StepOk { elapsed_ms: 10 }),
                }
            })
        }

        fn has_root_file<'a>(&'a self, repo: &'a str, name: &'a str) -> PortFuture<'a, bool> {
            Box::pin(async move {
                self.record(format!("has:{repo}:{name}"));
                self.script
                    .files
                    .get(repo)
                    .is_some_and(|files| files.contains(&name))
            })
        }

        fn run_install_py<'a>(
            &'a self,
            repo: &'a str,
            log: LogSink<'a>,
        ) -> PortFuture<'a, Result<StepOk, StepError>> {
            Box::pin(async move {
                self.record(format!("install_py:{repo}"));
                log("install.py: running".to_owned());
                match self.script.install_py_error.get(repo) {
                    Some(message) => Err(StepError::new(message.clone())),
                    None => Ok(StepOk { elapsed_ms: 20 }),
                }
            })
        }

        fn read_requirements<'a>(
            &'a self,
            repo: &'a str,
        ) -> PortFuture<'a, Result<ResolvedRequirements, StepError>> {
            Box::pin(async move {
                self.record(format!("read_requirements:{repo}"));
                match self.script.requirements.get(repo) {
                    Some(Ok(resolved)) => Ok(resolved.clone()),
                    Some(Err(message)) => Err(StepError::new(message.clone())),
                    None => Ok(ResolvedRequirements::default()),
                }
            })
        }

        fn installed_versions<'a>(
            &'a self,
            repo: &'a str,
            names: &'a [&'a str],
        ) -> PortFuture<'a, Result<Vec<(String, String)>, StepError>> {
            Box::pin(async move {
                self.record(format!("versions:{repo}:{}", names.join(",")));
                match &self.script.versions_error {
                    Some(message) => Err(StepError::new(message.clone())),
                    None => Ok(self.script.versions.clone()),
                }
            })
        }

        fn install_line<'a>(
            &'a self,
            repo: &'a str,
            line: InstallLine,
            log: LogSink<'a>,
        ) -> PortFuture<'a, Result<StepOk, StepError>> {
            Box::pin(async move {
                let args = line.args.join(" ");
                self.record(format!("install:{repo}:{args}"));
                self.installs
                    .lock()
                    .unwrap()
                    .push((repo.to_owned(), line.clone()));
                log(format!("uv: {args}"));
                match self.script.install_errors.get(&args) {
                    Some(message) => Err(StepError {
                        message: message.clone(),
                        elapsed_ms: self.script.failure_elapsed_ms,
                    }),
                    None => Ok(StepOk {
                        elapsed_ms: self.script.install_elapsed_ms,
                    }),
                }
            })
        }

        fn remove<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<(), StepError>> {
            Box::pin(async move {
                self.record(format!("remove:{repo}"));
                match &self.script.remove_error {
                    Some(message) => Err(StepError::new(message.clone())),
                    None => Ok(()),
                }
            })
        }
    }

    #[derive(Default)]
    struct GateState {
        running: bool,
        restart_error: Option<String>,
        held: AtomicBool,
        restarts: AtomicUsize,
    }

    struct FakeGate {
        state: Arc<GateState>,
    }

    impl MaintenanceGate for FakeGate {
        fn acquire(&self) -> PortFuture<'_, Box<dyn MaintenanceSession>> {
            Box::pin(async move {
                self.state.held.store(true, Ordering::SeqCst);
                Box::new(FakeSession {
                    state: Arc::clone(&self.state),
                }) as Box<dyn MaintenanceSession>
            })
        }
    }

    struct FakeSession {
        state: Arc<GateState>,
    }

    impl Drop for FakeSession {
        fn drop(&mut self) {
            self.state.held.store(false, Ordering::SeqCst);
        }
    }

    impl MaintenanceSession for FakeSession {
        fn is_running(&self) -> bool {
            self.state.running
        }

        fn restart(self: Box<Self>) -> PortFuture<'static, Result<(), String>> {
            Box::pin(async move {
                let session = self;
                session.state.restarts.fetch_add(1, Ordering::SeqCst);
                session.state.restart_error.clone().map_or(Ok(()), Err)
            })
        }
    }

    enum Record {
        Save {
            job: NodeJobStatus,
            items: Vec<NodeItemStatus>,
            changed: Vec<u32>,
            gate_held: bool,
        },
        Log {
            index: u32,
            line: String,
        },
    }

    struct FakeStore {
        records: Mutex<Vec<Record>>,
        gate: Arc<GateState>,
    }

    impl NodeJobStore for FakeStore {
        fn save<'a>(&'a self, job: &'a NodeInstallJob, changed: &'a [u32]) -> PortFuture<'a, ()> {
            Box::pin(async move {
                self.records.lock().unwrap().push(Record::Save {
                    job: job.status(),
                    items: job.items().iter().map(|item| item.status()).collect(),
                    changed: changed.to_vec(),
                    gate_held: self.gate.held.load(Ordering::SeqCst),
                });
            })
        }

        fn log(&self, job_id: &str, index: u32, line: &str) {
            assert_eq!(job_id, "job1");
            self.records.lock().unwrap().push(Record::Log {
                index,
                line: line.to_owned(),
            });
        }
    }

    struct Outcome {
        job: NodeInstallJob,
        calls: Vec<String>,
        installs: Vec<(String, InstallLine)>,
        records: Vec<Record>,
        gate: Arc<GateState>,
    }

    impl Outcome {
        /// `(job status, changed items, gate held)` of every save.
        fn saves(&self) -> Vec<(NodeJobStatus, Vec<u32>, bool)> {
            self.records
                .iter()
                .filter_map(|record| match record {
                    Record::Save {
                        job,
                        changed,
                        gate_held,
                        ..
                    } => Some((*job, changed.clone(), *gate_held)),
                    Record::Log { .. } => None,
                })
                .collect()
        }

        fn streamed(&self, item: u32) -> Vec<String> {
            self.records
                .iter()
                .filter_map(|record| match record {
                    Record::Log { index, line } if *index == item => Some(line.clone()),
                    _ => None,
                })
                .collect()
        }

        fn logs(&self, item: usize) -> Vec<String> {
            self.job.items()[item].logs().iter().cloned().collect()
        }

        fn status(&self, item: usize) -> NodeItemStatus {
            self.job.items()[item].status()
        }

        fn message(&self, item: usize) -> &str {
            self.job.items()[item].message()
        }

        fn called(&self, call: &str) -> bool {
            self.calls.iter().any(|candidate| candidate == call)
        }

        fn released(&self) -> bool {
            !self.gate.held.load(Ordering::SeqCst)
        }

        fn restarts(&self) -> usize {
            self.gate.restarts.load(Ordering::SeqCst)
        }
    }

    fn run(script: Script, gate: GateState, urls: &[&str]) -> Outcome {
        let workspace = FakeWorkspace::new(script);
        let gate = Arc::new(gate);
        let store = FakeStore {
            records: Mutex::new(Vec::new()),
            gate: Arc::clone(&gate),
        };
        let fake_gate = FakeGate {
            state: Arc::clone(&gate),
        };
        let job = NodeInstallJob::new("job1", 5, strings(urls)).unwrap();
        let job = block_on(RunNodeJob::new(&workspace, &store, &fake_gate).execute(job));
        Outcome {
            job,
            calls: workspace.calls.into_inner().unwrap(),
            installs: workspace.installs.into_inner().unwrap(),
            records: store.records.into_inner().unwrap(),
            gate,
        }
    }

    fn running_gate() -> GateState {
        GateState {
            running: true,
            ..GateState::default()
        }
    }

    fn files(repo: &str, list: &[&'static str]) -> HashMap<String, Vec<&'static str>> {
        HashMap::from([(repo.to_owned(), list.to_vec())])
    }

    fn spec(line: &str) -> (String, RequirementEntry) {
        (
            String::new(),
            RequirementEntry::Spec {
                line: line.to_owned(),
            },
        )
    }

    fn entry(entry: RequirementEntry) -> (String, RequirementEntry) {
        (String::new(), entry)
    }

    fn requirements(
        repo: &str,
        entries: Vec<(String, RequirementEntry)>,
        warnings: &[&str],
    ) -> HashMap<String, Result<ResolvedRequirements, String>> {
        HashMap::from([(
            repo.to_owned(),
            Ok(ResolvedRequirements {
                entries,
                warnings: strings(warnings),
            }),
        )])
    }

    fn requirements_script(entries: Vec<(String, RequirementEntry)>) -> Script {
        Script {
            files: files("repo", &["requirements.txt"]),
            requirements: requirements("repo", entries, &[]),
            ..Script::default()
        }
    }

    const REPO_URL: &str = "https://github.com/a/repo.git";

    // --- order, saves and the end of the job ---

    #[test]
    fn installs_items_in_order_and_saves_at_each_step() {
        let script = Script {
            already: HashSet::from(["two".to_owned()]),
            ..Script::default()
        };
        let outcome = run(
            script,
            GateState::default(),
            &[
                "https://github.com/a/one.git",
                "https://github.com/a/two",
                "nope",
            ],
        );

        assert_eq!(
            outcome.calls,
            [
                "prepare:one",
                "clone:https://github.com/a/one.git:one",
                "has:one:install.py",
                "has:one:requirements.txt",
                "prepare:two",
            ]
        );
        use NodeJobStatus::{Partial, Running};
        assert_eq!(
            outcome.saves(),
            [
                (Running, vec![], true),
                (Running, vec![0], true),
                (Running, vec![0], true),
                (Running, vec![1], true),
                (Running, vec![2], true),
                (Partial, vec![], false),
            ]
        );
        assert_eq!(outcome.status(0), NodeItemStatus::Installed);
        assert_eq!(outcome.message(0), "Installed one.");
        assert_eq!(
            outcome.job.items()[0].dependency_method(),
            Some(DependencyMethod::NoDependencies)
        );
        assert_eq!(outcome.status(1), NodeItemStatus::AlreadyInstalled);
        assert_eq!(
            outcome.message(1),
            "Custom node 'two' is already installed."
        );
        assert_eq!(outcome.job.items()[1].dependency_method(), None);
        assert_eq!(outcome.status(2), NodeItemStatus::Failed);
        assert_eq!(outcome.job.status(), NodeJobStatus::Partial);
        assert_eq!(
            outcome.job.message(),
            "Processed 3 custom node(s): 1 installed, 1 already installed, 1 failed."
        );
        assert!(outcome.released());
    }

    #[test]
    fn item_states_at_the_intermediate_saves() {
        let outcome = run(Script::default(), GateState::default(), &[REPO_URL]);
        let items: Vec<Vec<NodeItemStatus>> = outcome
            .records
            .iter()
            .filter_map(|record| match record {
                Record::Save { items, .. } => Some(items.clone()),
                Record::Log { .. } => None,
            })
            .collect();
        assert_eq!(
            items,
            [
                vec![NodeItemStatus::Queued],
                vec![NodeItemStatus::Installing],
                vec![NodeItemStatus::Installed],
                vec![NodeItemStatus::Installed],
            ]
        );
    }

    #[test]
    fn invalid_url_fails_during_the_run_without_touching_the_workspace() {
        let outcome = run(
            Script::default(),
            GateState::default(),
            &["ftp://example.com/a/b", "https://user@github.com/a/b"],
        );
        assert!(outcome.calls.is_empty());
        assert_eq!(outcome.message(0), "Repository URL must use HTTPS.");
        assert_eq!(
            outcome.message(1),
            "Repository URLs containing credentials are not supported."
        );
        assert_eq!(outcome.job.status(), NodeJobStatus::Failed);
        assert_eq!(outcome.job.items()[0].repository(), None);
        assert!(outcome.job.items()[0].logs().is_empty());
    }

    #[test]
    fn http_url_logs_a_warning_and_still_installs() {
        let outcome = run(
            Script::default(),
            GateState::default(),
            &["http://example.com/a/b"],
        );
        assert_eq!(outcome.status(0), NodeItemStatus::Installed);
        assert_eq!(
            outcome.logs(0)[0],
            "Warning: http://example.com/a/b uses http://; prefer https://."
        );
        assert_eq!(outcome.streamed(0), outcome.logs(0));
    }

    #[test]
    fn existing_folder_is_already_installed_and_nothing_else_runs() {
        let script = Script {
            already: HashSet::from(["repo".to_owned()]),
            ..Script::default()
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.calls, ["prepare:repo"]);
        assert_eq!(outcome.status(0), NodeItemStatus::AlreadyInstalled);
        assert!(!outcome.job.items()[0].created_dir());
        assert_eq!(outcome.job.status(), NodeJobStatus::Completed);
    }

    #[test]
    fn prepare_failure_fails_the_item_without_cleanup() {
        let script = Script {
            prepare_error: HashMap::from([("repo".to_owned(), "disk full".to_owned())]),
            ..Script::default()
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.calls, ["prepare:repo"]);
        assert_eq!(outcome.status(0), NodeItemStatus::Failed);
        assert_eq!(outcome.message(0), "disk full");
        assert!(!outcome.job.items()[0].created_dir());
    }

    #[test]
    fn clone_failure_removes_the_folder_and_keeps_the_output() {
        let script = Script {
            clone_error: HashMap::from([(
                "repo".to_owned(),
                "git clone failed with exit code 128: fatal".to_owned(),
            )]),
            ..Script::default()
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.status(0), NodeItemStatus::Failed);
        assert_eq!(
            outcome.message(0),
            "git clone failed with exit code 128: fatal"
        );
        assert_eq!(outcome.job.items()[0].dependency_method(), None);
        assert!(outcome.called("remove:repo"));
        assert!(!outcome.called("has:repo:install.py"));
        assert!(!outcome.job.items()[0].created_dir());
        assert_eq!(
            outcome.logs(0),
            [
                format!("Cloning {REPO_URL}"),
                "git: cloning repo".to_owned()
            ]
        );
        assert_eq!(outcome.job.status(), NodeJobStatus::Failed);
        // The folder was created and saved, then its removal was saved with the failure.
        assert_eq!(
            outcome.saves(),
            [
                (NodeJobStatus::Running, vec![], true),
                (NodeJobStatus::Running, vec![0], true),
                (NodeJobStatus::Running, vec![0], true),
                (NodeJobStatus::Failed, vec![], false),
            ]
        );
    }

    #[test]
    fn a_failed_removal_is_logged_and_keeps_the_folder_marked() {
        let script = Script {
            clone_error: HashMap::from([("repo".to_owned(), "boom".to_owned())]),
            remove_error: Some("permission denied".to_owned()),
            ..Script::default()
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.status(0), NodeItemStatus::Failed);
        assert!(outcome.job.items()[0].created_dir());
        assert_eq!(
            outcome.logs(0).last().unwrap(),
            "Could not remove repo: permission denied"
        );
    }

    #[test]
    fn install_py_failure_removes_the_folder() {
        let script = Script {
            files: files("repo", &["install.py", "requirements.txt"]),
            install_py_error: HashMap::from([(
                "repo".to_owned(),
                "install.py failed with exit code 1: ImportError".to_owned(),
            )]),
            ..Script::default()
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.status(0), NodeItemStatus::Failed);
        assert_eq!(
            outcome.message(0),
            "install.py failed with exit code 1: ImportError"
        );
        assert_eq!(outcome.job.items()[0].dependency_method(), None);
        assert!(outcome.called("remove:repo"));
        assert!(!outcome.called("has:repo:requirements.txt"));
        assert_eq!(
            outcome.logs(0),
            [
                format!("Cloning {REPO_URL}"),
                "git: cloning repo".to_owned(),
                "Running install.py".to_owned(),
                "install.py: running".to_owned(),
            ]
        );
    }

    // --- dependency method ---

    #[test]
    fn dependency_method_follows_the_files_present() {
        let mut script = Script {
            files: HashMap::from([
                ("neither".to_owned(), vec![]),
                ("script".to_owned(), vec!["install.py"]),
                ("both".to_owned(), vec!["install.py", "requirements.txt"]),
                ("reqs".to_owned(), vec!["requirements.txt"]),
            ]),
            ..Script::default()
        };
        script
            .requirements
            .extend(requirements("both", vec![spec("six")], &[]));
        script
            .requirements
            .extend(requirements("reqs", vec![spec("six")], &[]));
        let outcome = run(
            script,
            GateState::default(),
            &[
                "https://github.com/a/neither",
                "https://github.com/a/script",
                "https://github.com/a/both",
                "https://github.com/a/reqs",
            ],
        );
        let methods: Vec<_> = outcome
            .job
            .items()
            .iter()
            .map(|item| item.dependency_method())
            .collect();
        assert_eq!(
            methods,
            [
                Some(DependencyMethod::NoDependencies),
                Some(DependencyMethod::InstallPy),
                Some(DependencyMethod::RequirementsTxt),
                Some(DependencyMethod::RequirementsTxt),
            ]
        );
        assert!(outcome.called("install_py:script"));
        assert!(outcome.called("install_py:both"));
        assert!(!outcome.called("install_py:reqs"));
        assert!(outcome.called("read_requirements:both"));
        assert!(!outcome.called("read_requirements:script"));
        assert!(outcome.logs(1).contains(&"Running install.py".to_owned()));
        assert_eq!(outcome.job.status(), NodeJobStatus::Completed);
    }

    // --- requirements.txt ---

    #[test]
    fn installs_requirements_line_by_line_and_skips_protected_packages() {
        let index = || {
            entry(RequirementEntry::Global(strings(&[
                "--index-url",
                "https://idx/simple",
            ])))
        };
        let script = Script {
            versions: vec![
                ("torch".to_owned(), "2.10.0".to_owned()),
                ("numpy".to_owned(), "2.2.6".to_owned()),
            ],
            install_elapsed_ms: 1500,
            failure_elapsed_ms: 250,
            install_errors: HashMap::from([(
                "pillow".to_owned(),
                "error: no wheel\nsecond line".to_owned(),
            )]),
            files: files("repo", &["requirements.txt"]),
            requirements: requirements(
                "repo",
                vec![
                    index(),
                    spec("torch>=2"),
                    spec("numpy==1.0 ; python_version > \"3\""),
                    entry(RequirementEntry::Constraint("/abs/c.txt".to_owned())),
                    spec("six"),
                    index(),
                    entry(RequirementEntry::Editable(".".to_owned())),
                    spec("pillow"),
                    (
                        "sub".to_owned(),
                        RequirementEntry::Spec {
                            line: "tqdm".to_owned(),
                        },
                    ),
                ],
                &["Ignoring per-requirement options in: x --hash=abc"],
            ),
            ..Script::default()
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);

        assert_eq!(
            outcome.logs(0),
            [
                "Cloning https://github.com/a/repo.git",
                "git: cloning repo",
                "Found requirements.txt at requirements.txt (6 requirement(s))",
                "Ignoring per-requirement options in: x --hash=abc",
                "Requirements options applied to every install: --index-url \
                 https://idx/simple --constraint /abs/c.txt",
                "Protected packages (never installed or changed): numpy, torch, torchaudio, \
                 torchvision, transformers",
                "Reading installed versions: uv pip list --format json",
                "Pinned protected versions: numpy==2.2.6, torch==2.10.0",
                "[1/6] SKIPPED torch>=2 (protected, installed torch==2.10.0)",
                "[2/6] SKIPPED numpy==1.0 ; python_version > \"3\" (protected, installed \
                 numpy==2.2.6)",
                "[3/6] Installing six",
                "uv: six",
                "[3/6] OK six (1.5s)",
                "[4/6] Installing -e .",
                "uv: -e .",
                "[4/6] OK -e . (1.5s)",
                "[5/6] Installing pillow",
                "uv: pillow",
                "[5/6] FAILED pillow: error: no wheel (0.3s)",
                "[6/6] Installing tqdm",
                "uv: tqdm",
                "[6/6] OK tqdm (1.5s)",
                "Dependencies finished in 4.8s: 3 installed, 2 skipped (protected), 1 failed",
            ]
        );
        assert_eq!(outcome.streamed(0), outcome.logs(0));
        assert!(outcome.called("versions:repo:numpy,torch,torchaudio,torchvision,transformers"));
        // The protected entries never reach uv.
        assert!(!outcome.called("install:repo:torch>=2"));

        assert_eq!(outcome.status(0), NodeItemStatus::Installed);
        assert_eq!(
            outcome.job.items()[0].dependency_method(),
            Some(DependencyMethod::RequirementsTxt)
        );
        assert_eq!(
            outcome.message(0),
            "Installed repo, but 1 requirement(s) failed: pillow"
        );
        assert_eq!(outcome.job.status(), NodeJobStatus::Completed);
        assert_eq!(
            outcome.job.message(),
            "Processed 1 custom node(s): 1 installed, 0 already installed, 0 failed. \
             1 installed node(s) have failed requirements."
        );

        let pins = vec![
            ("numpy".to_owned(), "2.2.6".to_owned()),
            ("torch".to_owned(), "2.10.0".to_owned()),
        ];
        let runs: Vec<(&str, &[String])> = outcome
            .installs
            .iter()
            .map(|(_, line)| (line.cwd.as_str(), line.args.as_slice()))
            .collect();
        assert_eq!(
            runs,
            [
                ("", &strings(&["six"])[..]),
                ("", &strings(&["-e", "."])[..]),
                ("", &strings(&["pillow"])[..]),
                ("sub", &strings(&["tqdm"])[..]),
            ]
        );
        for (repo, line) in &outcome.installs {
            assert_eq!(repo, "repo");
            assert_eq!(line.pins, pins);
            assert_eq!(line.constraints, ["/abs/c.txt"]);
            assert_eq!(line.globals, ["--index-url", "https://idx/simple"]);
        }
    }

    #[test]
    fn protected_names_are_reported_as_not_installed_and_pins_may_be_empty() {
        let script = Script {
            install_elapsed_ms: 40,
            ..requirements_script(vec![spec("Torch"), spec("six")])
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        let logs = outcome.logs(0);
        assert!(logs.contains(&"Pinned protected versions: none installed".to_owned()));
        assert!(logs.contains(&"[1/2] SKIPPED Torch (protected, not installed)".to_owned()));
        assert!(logs.contains(&"[2/2] OK six (0.0s)".to_owned()));
        assert!(outcome.installs[0].1.pins.is_empty());
        assert!(outcome.installs[0].1.constraints.is_empty());
        assert!(outcome.installs[0].1.globals.is_empty());
        assert_eq!(outcome.message(0), "Installed repo.");
    }

    #[test]
    fn replaces_deprecated_pynvml_with_nvidia_ml_py() {
        let outcome = run(
            requirements_script(vec![spec("pynvml==11.5.0"), spec("six")]),
            GateState::default(),
            &[REPO_URL],
        );
        let logs = outcome.logs(0);
        let start = logs
            .iter()
            .position(|line| line.starts_with("[1/2]"))
            .unwrap();
        assert_eq!(
            logs[start..],
            [
                "[1/2] REPLACED pynvml==11.5.0 with nvidia-ml-py (pynvml is deprecated)",
                "[1/2] Installing nvidia-ml-py",
                "uv: nvidia-ml-py",
                "[1/2] OK nvidia-ml-py (0.0s)",
                "[2/2] Installing six",
                "uv: six",
                "[2/2] OK six (0.0s)",
                "Dependencies finished in 0.0s: 2 installed, 0 skipped (protected), 0 failed",
            ]
        );
        // uv only ever receives the replacement: no version, extras or markers, never pynvml.
        let runs: Vec<&[String]> = outcome
            .installs
            .iter()
            .map(|(_, line)| line.args.as_slice())
            .collect();
        assert_eq!(
            runs,
            [&strings(&["nvidia-ml-py"])[..], &strings(&["six"])[..]]
        );
        assert!(!outcome.calls.iter().any(|call| call.contains("pynvml")));
        assert_eq!(outcome.message(0), "Installed repo.");

        // A failed replacement is reported under its own name.
        let failing = Script {
            install_elapsed_ms: 40,
            failure_elapsed_ms: 250,
            install_errors: HashMap::from([(
                "nvidia-ml-py".to_owned(),
                "error: no wheel\nsecond line".to_owned(),
            )]),
            ..requirements_script(vec![spec("pynvml==11.5.0"), spec("six")])
        };
        let outcome = run(failing, GateState::default(), &[REPO_URL]);
        let logs = outcome.logs(0);
        assert!(logs.contains(&"[1/2] FAILED nvidia-ml-py: error: no wheel (0.3s)".to_owned()));
        assert!(!logs.iter().any(|line| line.contains("FAILED pynvml")));
        assert_eq!(outcome.status(0), NodeItemStatus::Installed);
        assert_eq!(
            outcome.message(0),
            "Installed repo, but 1 requirement(s) failed: nvidia-ml-py"
        );
    }

    #[test]
    fn only_protected_requirements_install_nothing_and_still_succeed() {
        let outcome = run(
            requirements_script(vec![spec("torch>=2")]),
            GateState::default(),
            &[REPO_URL],
        );
        assert!(
            !outcome
                .calls
                .iter()
                .any(|call| call.starts_with("versions:"))
        );
        let logs = outcome.logs(0);
        assert!(logs.contains(&"Nothing to install from requirements.txt.".to_owned()));
        assert!(logs.contains(&"[1/1] SKIPPED torch>=2 (protected)".to_owned()));
        assert_eq!(
            logs.last().unwrap(),
            "Dependencies finished in 0.0s: 0 installed, 1 skipped (protected), 0 failed"
        );
        assert_eq!(outcome.status(0), NodeItemStatus::Installed);
    }

    #[test]
    fn an_empty_requirements_file_is_still_the_dependency_method() {
        let outcome = run(
            requirements_script(Vec::new()),
            GateState::default(),
            &[REPO_URL],
        );
        let logs = outcome.logs(0);
        assert!(
            logs.contains(
                &"Found requirements.txt at requirements.txt (0 requirement(s))".to_owned()
            )
        );
        assert!(logs.contains(&"Nothing to install from requirements.txt.".to_owned()));
        assert_eq!(
            outcome.job.items()[0].dependency_method(),
            Some(DependencyMethod::RequirementsTxt)
        );
        assert_eq!(outcome.status(0), NodeItemStatus::Installed);
    }

    #[test]
    fn failing_every_requirement_fails_the_item_and_removes_the_folder() {
        let script = Script {
            install_errors: HashMap::from([
                ("a".to_owned(), "no".to_owned()),
                ("b".to_owned(), "no".to_owned()),
            ]),
            ..requirements_script(vec![spec("a"), spec("b")])
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.status(0), NodeItemStatus::Failed);
        assert_eq!(
            outcome.message(0),
            "Could not install any requirements from requirements.txt: a, b"
        );
        assert_eq!(outcome.job.items()[0].dependency_method(), None);
        assert!(outcome.called("remove:repo"));
        assert_eq!(outcome.job.status(), NodeJobStatus::Failed);
    }

    #[test]
    fn a_failed_package_listing_fails_the_item() {
        let script = Script {
            versions_error: Some("uv pip list failed with exit code 2: nope".to_owned()),
            ..requirements_script(vec![spec("six")])
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.status(0), NodeItemStatus::Failed);
        assert_eq!(
            outcome.message(0),
            "Could not read installed package versions: uv pip list failed with exit code 2: nope"
        );
        assert!(outcome.called("remove:repo"));
        assert!(
            !outcome
                .calls
                .iter()
                .any(|call| call.starts_with("install:"))
        );
    }

    #[test]
    fn an_unreadable_requirements_file_fails_the_item() {
        let script = Script {
            files: files("repo", &["requirements.txt"]),
            requirements: HashMap::from([("repo".to_owned(), Err("cannot read".to_owned()))]),
            ..Script::default()
        };
        let outcome = run(script, GateState::default(), &[REPO_URL]);
        assert_eq!(outcome.status(0), NodeItemStatus::Failed);
        assert_eq!(outcome.message(0), "cannot read");
        assert!(outcome.called("remove:repo"));
    }

    #[test]
    fn options_are_merged_once_each_and_split_for_uv() {
        let global = |args: &[&str]| entry(RequirementEntry::Global(strings(args)));
        let constraint = |path: &str| entry(RequirementEntry::Constraint(path.to_owned()));
        let entries = vec![
            constraint("a.txt"),
            global(&["--no-index"]),
            constraint("a.txt"),
            global(&["--no-index"]),
            constraint("b.txt"),
            global(&["--find-links", "x"]),
            spec("six"),
        ];
        let options = shared_options(&entries);
        assert_eq!(
            options,
            [
                strings(&["--constraint", "a.txt"]),
                strings(&["--no-index"]),
                strings(&["--constraint", "b.txt"]),
                strings(&["--find-links", "x"]),
            ]
        );
        let (constraints, globals) = split_options(&options);
        assert_eq!(constraints, ["a.txt", "b.txt"]);
        assert_eq!(globals, ["--no-index", "--find-links", "x"]);
    }

    // --- restart and the gate ---

    #[test]
    fn restarts_once_after_the_last_item_when_comfyui_is_running() {
        let outcome = run(
            Script::default(),
            running_gate(),
            &["https://github.com/a/one", "https://github.com/a/two"],
        );
        assert_eq!(outcome.restarts(), 1);
        assert!(outcome.job.restarted());
        assert_eq!(outcome.job.status(), NodeJobStatus::Completed);
        assert_eq!(
            outcome.job.message(),
            "Processed 2 custom node(s): 2 installed, 0 already installed, 0 failed. \
             ComfyUI was restarted."
        );
        // Every save but the terminal one happens under the gate; the terminal one after it.
        let saves = outcome.saves();
        let (last, earlier) = saves.split_last().unwrap();
        assert!(earlier.iter().all(|(_, _, held)| *held));
        assert_eq!(*last, (NodeJobStatus::Completed, vec![], false));
        assert!(outcome.released());
    }

    #[test]
    fn a_failed_restart_is_reported_and_the_gate_is_still_released() {
        let gate = GateState {
            restart_error: Some("restart refused".to_owned()),
            ..running_gate()
        };
        let outcome = run(Script::default(), gate, &["https://github.com/a/one"]);
        assert_eq!(outcome.restarts(), 1);
        assert!(!outcome.job.restarted());
        assert_eq!(
            outcome.job.message(),
            "Processed 1 custom node(s): 1 installed, 0 already installed, 0 failed. \
             ComfyUI restart failed: restart refused"
        );
        assert!(!outcome.saves().last().unwrap().2);
    }

    #[test]
    fn no_restart_when_comfyui_is_not_running() {
        let outcome = run(
            Script::default(),
            GateState::default(),
            &["https://github.com/a/one"],
        );
        assert_eq!(outcome.restarts(), 0);
        assert!(!outcome.job.restarted());
        assert!(!outcome.saves().last().unwrap().2);
    }

    #[test]
    fn no_restart_when_nothing_was_installed() {
        let script = Script {
            already: HashSet::from(["one".to_owned()]),
            ..Script::default()
        };
        let outcome = run(
            script,
            running_gate(),
            &["https://github.com/a/one", "ftp://bad/a/b"],
        );
        assert_eq!(outcome.restarts(), 0);
        assert!(!outcome.job.restarted());
        assert_eq!(outcome.job.status(), NodeJobStatus::Partial);
        assert_eq!(
            outcome.saves().last().unwrap(),
            &(NodeJobStatus::Partial, vec![], false)
        );
    }

    #[test]
    fn the_job_starts_only_after_the_gate_is_held() {
        let outcome = run(
            Script::default(),
            GateState::default(),
            &["https://github.com/a/one"],
        );
        // The first save is the `running` transition, and it happens under the gate.
        assert_eq!(outcome.saves()[0], (NodeJobStatus::Running, vec![], true));
    }

    #[test]
    fn a_job_that_is_not_queued_is_returned_unchanged() {
        let workspace = FakeWorkspace::new(Script::default());
        let gate = Arc::new(GateState::default());
        let store = FakeStore {
            records: Mutex::new(Vec::new()),
            gate: Arc::clone(&gate),
        };
        let fake_gate = FakeGate {
            state: Arc::clone(&gate),
        };
        let mut job = NodeInstallJob::new("job1", 5, strings(&[REPO_URL])).unwrap();
        job.start().unwrap();
        let before = job.clone();
        let after = block_on(RunNodeJob::new(&workspace, &store, &fake_gate).execute(job));
        assert_eq!(after, before);
        assert!(workspace.calls.into_inner().unwrap().is_empty());
        assert!(store.records.into_inner().unwrap().is_empty());
        assert!(!gate.held.load(Ordering::SeqCst));
    }

    #[test]
    fn execute_future_is_send() {
        fn assert_send<T: Send>(_: &T) {}
        let workspace = FakeWorkspace::new(Script::default());
        let gate = Arc::new(GateState::default());
        let store = FakeStore {
            records: Mutex::new(Vec::new()),
            gate: Arc::clone(&gate),
        };
        let fake_gate = FakeGate { state: gate };
        let use_case = RunNodeJob::new(&workspace, &store, &fake_gate);
        let job = NodeInstallJob::new("job1", 5, strings(&[REPO_URL])).unwrap();
        let future = use_case.execute(job);
        assert_send(&future);
        assert_eq!(block_on(future).status(), NodeJobStatus::Completed);
    }

    // --- helpers ---

    #[test]
    fn seconds_round_to_tenths() {
        assert_eq!(seconds(0), "0.0s");
        assert_eq!(seconds(49), "0.0s");
        assert_eq!(seconds(50), "0.1s");
        assert_eq!(seconds(949), "0.9s");
        assert_eq!(seconds(950), "1.0s");
        assert_eq!(seconds(12_345), "12.3s");
        assert!(seconds(u64::MAX).ends_with('s'));
    }

    #[test]
    fn step_error_new_is_untimed() {
        let error = StepError::new("x");
        assert_eq!(error.message, "x");
        assert_eq!(error.elapsed_ms, 0);
    }

    #[test]
    #[should_panic(expected = "invalid custom-node job operation")]
    fn an_invalid_transition_is_a_bug_and_panics() {
        valid(Err::<(), _>(NodeJobError::NoSuchItem { index: 1 }));
    }
}
