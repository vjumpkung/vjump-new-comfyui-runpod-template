use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use application::{
    acquisition::PortFuture,
    custom_nodes::{
        InstallLine, LogSink, MaintenanceGate, MaintenanceSession, NodeWorkspace, Prepared,
        ResolvedRequirements, StepError, StepOk,
    },
};
use domain::custom_nodes::INTERRUPTED_MESSAGE;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::Semaphore;

use super::*;

const SECRET: &str = "registered-secret-value-42";

pub(crate) struct Env {
    _temp: TempDir,
    pub(crate) config: NodesConfig,
}

impl Env {
    pub(crate) fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let config = NodesConfig {
            custom_nodes_dir: root.join("comfy").join("custom_nodes"),
            state_dir: root.join("state"),
            git: PathBuf::from("git"),
            python: PathBuf::from("python3"),
            uv: PathBuf::from("uv"),
        };
        Self {
            _temp: temp,
            config,
        }
    }

    fn state_file(&self) -> PathBuf {
        store::file_path(&self.config.state_dir)
    }
}

/// Stands in for the real tools. Folder handling is real, so `prepare` and `remove` behave as
/// they do in production; a clone just writes a marker file.
pub(crate) struct FakeWorkspace {
    tools: ProcessNodeTools,
    custom_nodes: PathBuf,
    failing: Vec<String>,
    calls: Mutex<Vec<String>>,
}

impl FakeWorkspace {
    pub(crate) fn new(config: &NodesConfig, failing: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            tools: ProcessNodeTools::with_env(config, Arc::new(Redactor::default()), Vec::new()),
            custom_nodes: config.custom_nodes_dir.clone(),
            failing: failing.iter().map(|name| (*name).to_owned()).collect(),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn record(&self, call: String) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl NodeWorkspace for FakeWorkspace {
    fn prepare<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<Prepared, StepError>> {
        self.tools.prepare(repo)
    }

    fn clone_repo<'a>(
        &'a self,
        url: &'a str,
        repo: &'a str,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async move {
            self.record(format!("clone {repo}"));
            if self.failing.iter().any(|name| name == repo) {
                return Err(StepError::new("fake clone failure"));
            }
            log(format!("fake clone of {url}"));
            fs::write(self.custom_nodes.join(repo).join(".cloned"), url).unwrap();
            Ok(StepOk { elapsed_ms: 1 })
        })
    }

    fn has_root_file<'a>(&'a self, _repo: &'a str, _name: &'a str) -> PortFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn run_install_py<'a>(
        &'a self,
        _repo: &'a str,
        _log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async { Ok(StepOk { elapsed_ms: 0 }) })
    }

    fn read_requirements<'a>(
        &'a self,
        _repo: &'a str,
    ) -> PortFuture<'a, Result<ResolvedRequirements, StepError>> {
        Box::pin(async { Ok(ResolvedRequirements::default()) })
    }

    fn installed_versions<'a>(
        &'a self,
        _repo: &'a str,
        _names: &'a [&'a str],
    ) -> PortFuture<'a, Result<Vec<(String, String)>, StepError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn install_line<'a>(
        &'a self,
        _repo: &'a str,
        _line: InstallLine,
        _log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async { Ok(StepOk { elapsed_ms: 0 }) })
    }

    fn remove<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<(), StepError>> {
        Box::pin(async move {
            self.record(format!("remove {repo}"));
            self.tools.remove(repo).await
        })
    }
}

/// A gate that admits as many jobs as it has permits.
struct FakeGate {
    permits: Semaphore,
    running: bool,
    restart_error: Option<&'static str>,
    restarts: Arc<AtomicUsize>,
}

impl FakeGate {
    fn with_permits(permits: usize, running: bool) -> Arc<Self> {
        Arc::new(Self {
            permits: Semaphore::new(permits),
            running,
            restart_error: None,
            restarts: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn open(running: bool) -> Arc<Self> {
        Self::with_permits(1000, running)
    }

    fn failing_restart(error: &'static str) -> Arc<Self> {
        Arc::new(Self {
            permits: Semaphore::new(1000),
            running: true,
            restart_error: Some(error),
            restarts: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn restarts(&self) -> usize {
        self.restarts.load(Ordering::SeqCst)
    }
}

struct FakeSession {
    running: bool,
    restart_error: Option<&'static str>,
    restarts: Arc<AtomicUsize>,
}

impl MaintenanceGate for FakeGate {
    fn acquire(&self) -> PortFuture<'_, Box<dyn MaintenanceSession>> {
        Box::pin(async move {
            self.permits.acquire().await.unwrap().forget();
            Box::new(FakeSession {
                running: self.running,
                restart_error: self.restart_error,
                restarts: Arc::clone(&self.restarts),
            }) as Box<dyn MaintenanceSession>
        })
    }
}

impl MaintenanceSession for FakeSession {
    fn is_running(&self) -> bool {
        self.running
    }

    fn restart(self: Box<Self>) -> PortFuture<'static, Result<(), String>> {
        Box::pin(async move {
            self.restarts.fetch_add(1, Ordering::SeqCst);
            self.restart_error
                .map_or(Ok(()), |error| Err(error.to_owned()))
        })
    }
}

async fn wait_for<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(value) = probe() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

pub(crate) async fn finished(jobs: &NodeJobs, id: &str) -> NodeInstallJob {
    wait_for("the job to finish", || {
        jobs.get(id).filter(NodeInstallJob::is_finished)
    })
    .await
}

async fn open_with(
    env: &Env,
    workspace: Arc<dyn NodeWorkspace>,
    gate: Arc<dyn MaintenanceGate>,
    redactor: &Arc<Redactor>,
) -> NodeJobs {
    NodeJobs::open(env.config.clone(), workspace, gate, Arc::clone(redactor))
        .await
        .unwrap()
}

async fn service(env: &Env, workspace: &Arc<FakeWorkspace>, gate: &Arc<FakeGate>) -> NodeJobs {
    open_with(
        env,
        Arc::clone(workspace) as Arc<dyn NodeWorkspace>,
        Arc::clone(gate) as Arc<dyn MaintenanceGate>,
        &Arc::new(Redactor::default()),
    )
    .await
}

pub(crate) fn url(repo: &str) -> String {
    format!("https://github.com/octo/{repo}.git")
}

fn is_lower_hex_32(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[tokio::test]
async fn v1_admission_reports_every_bad_url_and_refuses_a_second_active_job() {
    let env = Env::new();
    let workspace = FakeWorkspace::new(&env.config, &[]);
    let gate = FakeGate::with_permits(0, false);
    let jobs = service(&env, &workspace, &gate).await;

    assert_eq!(
        invalid_fields(&jobs, Vec::new()).await,
        [FieldError {
            field: "urls".to_owned(),
            message: "Provide at least one custom node URL.".to_owned()
        }]
    );
    let many: Vec<String> = (0..101).map(|n| url(&format!("repo{n}"))).collect();
    assert_eq!(
        invalid_fields(&jobs, many).await[0].message,
        "Provide at most 100 custom node URLs."
    );
    let bad = invalid_fields(
        &jobs,
        vec![
            url("a"),
            "ftp://example.invalid/o/r".to_owned(),
            url("a"),
            format!("  {}  ", url("a")),
            "http://github.com/octo/insecure".to_owned(),
        ],
    )
    .await;
    let names: Vec<&str> = bad.iter().map(|error| error.field.as_str()).collect();
    assert_eq!(names, ["urls[1]", "urls[2]", "urls[3]"]);
    assert_eq!(bad[0].message, "Repository URL must use HTTPS.");
    assert_eq!(bad[1].message, "Duplicate of urls[0].");
    assert_eq!(bad[2].message, "Duplicate of urls[0].");

    let first = jobs.submit_v1(vec![url("first")]).await.unwrap();
    assert!(is_lower_hex_32(first.id()));
    assert_eq!(first.status(), NodeJobStatus::Queued);
    assert_eq!(first.message(), "Queued 1 custom node(s) for installation.");
    assert!(!first.restarted());
    assert_eq!(
        jobs.submit_v1(vec![url("other")]).await,
        Err(SubmitError::Busy)
    );
    // LEG-2 always queues, behind the first job.
    let second = jobs.submit_legacy(vec![url("second")]).await.unwrap();
    let listed: Vec<String> = jobs.list().iter().map(|job| job.id().to_owned()).collect();
    assert_eq!(listed, [second.id(), first.id()]);

    gate.permits.add_permits(2);
    finished(&jobs, first.id()).await;
    finished(&jobs, second.id()).await;
    assert_eq!(workspace.calls(), ["clone first", "clone second"]);
    assert!(jobs.submit_v1(vec![url("third")]).await.is_ok());
}

async fn invalid_fields(jobs: &NodeJobs, urls: Vec<String>) -> Vec<FieldError> {
    match jobs.submit_v1(urls).await {
        Err(SubmitError::Invalid(fields)) => fields,
        other => panic!("expected an invalid submission, got {other:?}"),
    }
}

#[tokio::test]
async fn legacy_admission_checks_only_the_count_and_a_bad_url_fails_its_item() {
    let env = Env::new();
    let workspace = FakeWorkspace::new(&env.config, &[]);
    let gate = FakeGate::open(false);
    let jobs = service(&env, &workspace, &gate).await;

    assert!(matches!(
        jobs.submit_legacy(Vec::new()).await,
        Err(SubmitError::Invalid(_))
    ));
    let queued = jobs
        .submit_legacy(vec!["not a url".to_owned(), url("good")])
        .await
        .unwrap();
    assert_eq!(queued.status(), NodeJobStatus::Queued);
    assert_eq!(queued.items()[0].repository(), None);
    let done = finished(&jobs, queued.id()).await;
    assert_eq!(done.status(), NodeJobStatus::Partial);
    assert_eq!(done.items()[0].status(), NodeItemStatus::Failed);
    assert_eq!(
        done.items()[0].message(),
        "Repository URL must not contain whitespace or control characters."
    );
    assert_eq!(done.items()[1].status(), NodeItemStatus::Installed);
    assert_eq!(
        done.items()[1].dependency_method(),
        Some(DependencyMethod::NoDependencies)
    );
    assert!(
        done.message()
            .starts_with("Processed 2 custom node(s): 1 installed, 0 already installed, 1 failed.")
    );
}

async fn run_one(
    env: &Env,
    gate: &Arc<FakeGate>,
    failing: &[&str],
    repos: &[&str],
) -> NodeInstallJob {
    let workspace = FakeWorkspace::new(&env.config, failing);
    let jobs = service(env, &workspace, gate).await;
    let job = jobs
        .submit_legacy(repos.iter().map(|repo| url(repo)).collect())
        .await
        .unwrap();
    finished(&jobs, job.id()).await
}

#[tokio::test]
async fn comfyui_restarts_once_only_when_something_installed_and_it_is_running() {
    // Something installed and ComfyUI running: one restart, recorded on the job.
    let env = Env::new();
    let gate = FakeGate::open(true);
    let done = run_one(&env, &gate, &["bad"], &["good", "bad"]).await;
    assert_eq!(done.status(), NodeJobStatus::Partial);
    assert!(done.restarted());
    assert!(done.message().ends_with(" ComfyUI was restarted."));
    assert_eq!(gate.restarts(), 1);

    // Installed, but ComfyUI is not running: nothing to restart.
    let env = Env::new();
    let gate = FakeGate::open(false);
    let done = run_one(&env, &gate, &[], &["good"]).await;
    assert_eq!(done.status(), NodeJobStatus::Completed);
    assert!(!done.restarted());
    assert_eq!(gate.restarts(), 0);

    // Running, but nothing installed.
    let env = Env::new();
    let gate = FakeGate::open(true);
    let done = run_one(&env, &gate, &["bad"], &["bad"]).await;
    assert_eq!(done.status(), NodeJobStatus::Failed);
    assert!(!done.restarted());
    assert_eq!(gate.restarts(), 0);

    // A failed restart is reported and does not undo the install.
    let env = Env::new();
    let gate = FakeGate::failing_restart("boom");
    let done = run_one(&env, &gate, &[], &["good"]).await;
    assert_eq!(done.status(), NodeJobStatus::Completed);
    assert!(!done.restarted());
    assert!(done.message().ends_with(" ComfyUI restart failed: boom"));
    assert_eq!(gate.restarts(), 1);
}

#[tokio::test]
async fn a_job_publishes_item_job_and_log_events_in_order() {
    let env = Env::new();
    let workspace = FakeWorkspace::new(&env.config, &[]);
    let gate = FakeGate::open(false);
    let jobs = service(&env, &workspace, &gate).await;
    let mut events = jobs.subscribe();
    let job = jobs.submit_legacy(vec![url("evented")]).await.unwrap();

    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
            .await
            .expect("events keep coming")
            .unwrap();
        let last = matches!(
            &event,
            NodeEvent::Job {
                status: NodeJobStatus::Completed,
                ..
            }
        );
        seen.push(event);
        if last {
            break;
        }
    }
    let position = |wanted: &dyn Fn(&NodeEvent) -> bool| seen.iter().position(wanted).unwrap();
    let queued = position(
        &|event| matches!(event, NodeEvent::Job { status: NodeJobStatus::Queued, job_id, .. } if job_id == job.id()),
    );
    let running = position(&|event| {
        matches!(
            event,
            NodeEvent::Job {
                status: NodeJobStatus::Running,
                ..
            }
        )
    });
    let installing = position(&|event| {
        matches!(
            event,
            NodeEvent::Item {
                status: NodeItemStatus::Installing,
                index: 0,
                ..
            }
        )
    });
    let log = position(
        &|event| matches!(event, NodeEvent::Log { line, .. } if line == &format!("fake clone of {}", url("evented"))),
    );
    let installed = position(
        &|event| matches!(event, NodeEvent::Item { status: NodeItemStatus::Installed, repository: Some(repository), dependency_method: Some(DependencyMethod::NoDependencies), .. } if repository == "evented"),
    );
    assert!(queued < running && running < installing && installing < log && log < installed);
    assert!(installed < seen.len() - 1);
}

#[tokio::test]
async fn jobs_survive_a_restart_and_only_the_newest_twenty_are_kept() {
    let env = Env::new();
    let workspace = FakeWorkspace::new(&env.config, &[]);
    let gate = FakeGate::open(false);
    let jobs = service(&env, &workspace, &gate).await;
    let mut last = String::new();
    for number in 0..22 {
        let job = jobs
            .submit_legacy(vec![url(&format!("repo{number}"))])
            .await
            .unwrap();
        finished(&jobs, job.id()).await;
        last = job.id().to_owned();
    }
    let listed = jobs.list();
    assert_eq!(listed.len(), 20);
    assert_eq!(listed[0].id(), last);
    assert_eq!(listed[0].items()[0].repository(), Some("repo21"));
    assert_eq!(listed[19].items()[0].repository(), Some("repo2"));
    jobs.shutdown().await;

    let text = fs::read_to_string(env.state_file()).unwrap();
    assert!(text.starts_with(r#"{"version":1,"jobs":["#), "{text}");
    let reopened = service(&env, &workspace, &gate).await;
    let again = reopened.list();
    assert_eq!(again.len(), 20);
    assert_eq!(again[0], listed[0]);
    assert_eq!(reopened.get(&last), Some(listed[0].clone()));
    assert_eq!(reopened.get("missing"), None);
    reopened.shutdown().await;
}

#[tokio::test]
async fn secrets_never_reach_job_state_events_or_the_state_file() {
    let env = Env::new();
    let redactor = Arc::new(Redactor::default());
    redactor.register_secret(SECRET);
    let workspace = FakeWorkspace::new(&env.config, &[]);
    let jobs = open_with(
        &env,
        Arc::clone(&workspace) as Arc<dyn NodeWorkspace>,
        FakeGate::open(false),
        &redactor,
    )
    .await;
    let mut events = jobs.subscribe();
    let job = jobs
        .submit_legacy(vec![
            format!("https://github.com/{SECRET}/clean.git"),
            "https://user:hunter2@github.com/octo/credentials.git".to_owned(),
        ])
        .await
        .unwrap();
    let done = finished(&jobs, job.id()).await;
    // The final events follow the final state, so wait for them before reading.
    let mut text = format!("{job:?}{done:?}");
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(300), events.recv()).await
    {
        text.push_str(&format!("{event:?}"));
    }
    text.push_str(&fs::read_to_string(env.state_file()).unwrap());
    assert!(!text.contains(SECRET), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(text.contains("[REDACTED]"));
    assert_eq!(done.items()[0].status(), NodeItemStatus::Installed);
    assert_eq!(done.items()[1].status(), NodeItemStatus::Failed);
    assert_eq!(
        done.items()[1].message(),
        "Repository URLs containing credentials are not supported."
    );
}

#[tokio::test]
async fn recovery_fails_a_running_job_and_removes_only_folders_it_created() {
    let env = Env::new();
    let nodes = env.config.custom_nodes_dir.clone();
    fs::create_dir_all(&nodes).unwrap();
    for name in ["partial", "kept", "done"] {
        fs::create_dir_all(nodes.join(name)).unwrap();
        fs::write(nodes.join(name).join("file.txt"), "x").unwrap();
    }
    let item = |index: u32, repo: &str, status: &str, created_dir: bool| {
        json!({
            "index": index,
            "url": url(repo),
            "repository": repo,
            "status": status,
            "dependency_method": null,
            "message": "m",
            "logs": ["Cloning"],
            "created_dir": created_dir,
        })
    };
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut running_items = vec![
        item(0, "partial", "installing", true),
        item(1, "kept", "installing", false),
        item(2, "done", "installed", true),
        item(3, "later", "queued", false),
    ];
    #[cfg(unix)]
    {
        // The folder was swapped for a symlink after the job created it.
        let outside = env._temp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "precious").unwrap();
        std::os::unix::fs::symlink(&outside, nodes.join("linked")).unwrap();
        running_items.push(item(4, "linked", "installing", true));
    }
    let running_id = "a".repeat(32);
    let queued_id = "b".repeat(32);
    let state = json!({"version": 1, "jobs": [
        {"job_id": running_id, "status": "running", "message": "Installing 4 custom node(s).",
         "restarted": false, "created_at": 1, "results": running_items},
        {"job_id": queued_id, "status": "queued", "message": "Queued 1 custom node(s) for installation.",
         "restarted": false, "created_at": 2, "results": [item(0, "fresh", "queued", false)]},
    ]});
    fs::create_dir_all(&env.config.state_dir).unwrap();
    fs::write(env.state_file(), state.to_string()).unwrap();

    let workspace = FakeWorkspace::new(&env.config, &[]);
    let jobs = service(&env, &workspace, &FakeGate::open(false)).await;

    // The queued job survived the restart untouched and then ran.
    let fresh = finished(&jobs, &queued_id).await;
    assert_eq!(fresh.status(), NodeJobStatus::Completed);
    assert_eq!(fresh.items()[0].status(), NodeItemStatus::Installed);
    assert!(nodes.join("fresh").join(".cloned").is_file());

    let recovered = jobs.get(&running_id).unwrap();
    assert_eq!(recovered.status(), NodeJobStatus::Failed);
    assert_eq!(recovered.message(), INTERRUPTED_MESSAGE);
    let statuses: Vec<NodeItemStatus> = recovered
        .items()
        .iter()
        .map(NodeInstallItem::status)
        .collect();
    assert_eq!(
        &statuses[..4],
        [
            NodeItemStatus::Failed,
            NodeItemStatus::Failed,
            NodeItemStatus::Installed,
            NodeItemStatus::Failed,
        ]
    );
    assert_eq!(recovered.items()[0].message(), INTERRUPTED_MESSAGE);
    assert!(!recovered.items()[0].created_dir());
    assert!(
        recovered.items()[0]
            .logs()
            .iter()
            .any(|line| line.starts_with("Removed the incomplete folder partial"))
    );

    assert!(
        !nodes.join("partial").exists(),
        "the job's own partial clone goes"
    );
    assert!(
        nodes.join("kept").join("file.txt").is_file(),
        "a folder the job did not create stays"
    );
    assert!(
        nodes.join("done").join("file.txt").is_file(),
        "an installed node stays"
    );
    let removed: Vec<String> = workspace
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("remove"))
        .collect();
    assert!(removed.contains(&"remove partial".to_owned()));
    assert!(!removed.contains(&"remove kept".to_owned()));
    assert!(!removed.contains(&"remove done".to_owned()));
    #[cfg(unix)]
    {
        assert!(nodes.join("linked").is_symlink());
        assert!(env._temp.path().join("outside").join("keep.txt").is_file());
        assert!(recovered.items()[4].created_dir());
        assert!(
            recovered.items()[4]
                .logs()
                .iter()
                .any(|line| line.contains("left untouched"))
        );
    }

    let stored: Value =
        serde_json::from_str(&fs::read_to_string(env.state_file()).unwrap()).unwrap();
    assert_eq!(stored["jobs"][0]["status"], "failed");
    assert_eq!(stored["jobs"][0]["results"][0]["created_dir"], false);
    jobs.shutdown().await;
}

#[tokio::test]
async fn an_unreadable_or_newer_state_file_is_moved_aside_and_the_service_starts_empty() {
    for content in ["{ not json", r#"{"version":2,"jobs":[]}"#] {
        let env = Env::new();
        fs::create_dir_all(&env.config.state_dir).unwrap();
        fs::write(env.state_file(), content).unwrap();
        let workspace = FakeWorkspace::new(&env.config, &[]);
        let jobs = service(&env, &workspace, &FakeGate::open(false)).await;
        assert!(jobs.list().is_empty());
        let backups = fs::read_dir(&env.config.state_dir)
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("node_jobs.json.bak-")
            })
            .count();
        assert_eq!(backups, 1, "{content}");
        jobs.shutdown().await;
    }
}

#[cfg(unix)]
mod unix_tools {
    use std::{ffi::OsString, os::unix::fs::PermissionsExt, path::Path};

    use super::*;

    const URL: &str = "https://github.com/octo/fixture-node.git";
    const REPO: &str = "fixture-node";
    const CANARY: &str = "canary-token-0123456789abcdef";

    const GIT: &str = r#"
printf '%s\n' "$@" > '@REC@/git.argv'
env | sort > '@REC@/git.env'
pwd > '@REC@/git.cwd'
echo call >> '@REC@/git.calls'
if [ -f '@REC@/git.block' ]; then
  while [ ! -f '@REC@/git.release' ]; do sleep 0.05; done
fi
for last; do :; done
cp -R '@FIXTURE@/.' "$last/"
echo "Cloning into '$last'..." >&2
touch '@REC@/git.done'
"#;

    const PYTHON: &str = r#"
printf '%s\n' "$@" > '@REC@/python.argv'
pwd > '@REC@/python.cwd'
env | sort > '@REC@/python.env'
exec /bin/sh "$@"
"#;

    const UV: &str = r#"
echo "CWD $(pwd)" >> '@REC@/uv.log'
echo "ARGS $*" >> '@REC@/uv.log'
env | sort > '@REC@/uv.env'
case "$1 $2" in
  "pip list")
    echo "Using Python 3.12" >&2
    echo '[{"name":"torch","version":"2.10.0"},{"name":"numpy","version":"2.2.6"},{"name":"Pillow","version":"10.0"}]'
    ;;
  "pip install")
    prev=""
    for arg in "$@"; do
      if [ "$prev" = "-c" ]; then cat "$arg" >> '@REC@/uv.constraints'; fi
      prev="$arg"
    done
    echo "Installed $*"
    ;;
esac
"#;

    const INSTALL_PY: &str = r#"pwd > install-ran.txt
echo "install.py is running"
env | sort | sed 's/^/ENV /'
echo "leak @SECRET@ end"
"#;

    const REQUIREMENTS: &str =
        "torch>=2\nnumpy==1.0 ; python_version > \"3\"\nsix  # comment\n\n# comment\n";

    fn write_script(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh{body}")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct Lab {
        env: Env,
        record: PathBuf,
    }

    impl Lab {
        fn new() -> Self {
            Self::with_git(GIT)
        }

        fn with_git(git: &str) -> Self {
            let mut env = Env::new();
            let root = env._temp.path().to_owned();
            let record = root.join("record");
            let fixture = root.join("fixture");
            fs::create_dir_all(&record).unwrap();
            fs::create_dir_all(&fixture).unwrap();
            fs::write(
                fixture.join("install.py"),
                INSTALL_PY.replace("@SECRET@", SECRET),
            )
            .unwrap();
            fs::write(fixture.join("requirements.txt"), REQUIREMENTS).unwrap();
            let fill = |body: &str| {
                body.replace("@REC@", record.to_str().unwrap())
                    .replace("@FIXTURE@", fixture.to_str().unwrap())
            };
            env.config.git = root.join("bin").join("git");
            env.config.python = root.join("venv").join("bin").join("python");
            env.config.uv = root.join("bin").join("uv");
            write_script(&env.config.git, &fill(git));
            write_script(&env.config.python, &fill(PYTHON));
            write_script(&env.config.uv, &fill(UV));
            // The tools run in `custom_nodes`; a job creates it, a direct call does not.
            fs::create_dir_all(&env.config.custom_nodes_dir).unwrap();
            Self { env, record }
        }

        fn custom_nodes(&self) -> &Path {
            &self.env.config.custom_nodes_dir
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.record.join(name)).unwrap_or_default()
        }

        /// A manager environment full of secrets that must not reach the tools.
        fn manager_env(&self) -> Vec<(OsString, OsString)> {
            let mut env = vec![
                (
                    OsString::from("PATH"),
                    std::env::var_os("PATH").unwrap_or_default(),
                ),
                (OsString::from("HOME"), self.env._temp.path().into()),
                (
                    OsString::from("PIP_INDEX_URL"),
                    OsString::from("https://pypi.invalid/simple"),
                ),
            ];
            for name in [
                "HF_TOKEN",
                "CIVITAI_TOKEN",
                "MANAGER_AUTH_TOKEN",
                "RUNPOD_API_KEY",
                "VENDOR_API_KEY",
            ] {
                env.push((OsString::from(name), OsString::from(CANARY)));
            }
            env
        }

        fn tools(&self, redactor: &Arc<Redactor>) -> Arc<ProcessNodeTools> {
            Arc::new(ProcessNodeTools::with_env(
                &self.env.config,
                Arc::clone(redactor),
                self.manager_env(),
            ))
        }

        async fn open(&self, redactor: &Arc<Redactor>) -> NodeJobs {
            open_with(
                &self.env,
                self.tools(redactor),
                FakeGate::open(false),
                redactor,
            )
            .await
        }
    }

    fn redactor() -> Arc<Redactor> {
        let redactor = Arc::new(Redactor::default());
        redactor.register_secret(CANARY);
        redactor.register_secret(SECRET);
        redactor
    }

    fn same_path(left: &str, right: &Path) -> bool {
        Path::new(left.trim()).canonicalize().unwrap() == right.canonicalize().unwrap()
    }

    async fn events_until_finished(
        events: &mut broadcast::Receiver<NodeEvent>,
        id: &str,
    ) -> Vec<NodeEvent> {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
                .await
                .expect("events keep coming")
                .unwrap();
            let last = matches!(&event, NodeEvent::Job { job_id, status, .. }
                if job_id == id && !matches!(status, NodeJobStatus::Queued | NodeJobStatus::Running));
            seen.push(event);
            if last {
                return seen;
            }
        }
    }

    /// E2, E3, NFR-SEC-1 and NFR-SEC-8 in one run of a fixture repository.
    #[tokio::test]
    async fn a_fixture_repository_installs_with_the_fixed_command_forms_and_a_clean_environment() {
        let lab = Lab::new();
        let redactor = redactor();
        let jobs = lab.open(&redactor).await;
        let mut events = jobs.subscribe();
        let job = jobs.submit_v1(vec![URL.to_owned()]).await.unwrap();
        let seen = events_until_finished(&mut events, job.id()).await;
        let done = finished(&jobs, job.id()).await;

        assert_eq!(
            done.status(),
            NodeJobStatus::Completed,
            "{}",
            done.message()
        );
        let item = &done.items()[0];
        assert_eq!(item.status(), NodeItemStatus::Installed);
        // install.py and requirements.txt both ran: requirements.txt wins.
        assert_eq!(
            item.dependency_method(),
            Some(DependencyMethod::RequirementsTxt)
        );
        assert_eq!(item.message(), "Installed fixture-node.");
        let destination = lab.custom_nodes().join(REPO);

        // git: the exact argv, run in custom_nodes, with prompts off and a low-speed abort.
        let argv: Vec<String> = lab.read("git.argv").lines().map(str::to_owned).collect();
        assert_eq!(
            argv,
            [
                "clone".to_owned(),
                "--depth=1".to_owned(),
                "--single-branch".to_owned(),
                "--no-tags".to_owned(),
                "--".to_owned(),
                URL.to_owned(),
                destination.to_str().unwrap().to_owned(),
            ]
        );
        assert!(same_path(&lab.read("git.cwd"), lab.custom_nodes()));
        let git_env = lab.read("git.env");
        for line in [
            "GIT_TERMINAL_PROMPT=0",
            "GIT_HTTP_LOW_SPEED_LIMIT=1000",
            "GIT_HTTP_LOW_SPEED_TIME=60",
            "PIP_INDEX_URL=https://pypi.invalid/simple",
        ] {
            assert!(
                git_env.lines().any(|candidate| candidate == line),
                "{line}\n{git_env}"
            );
        }
        assert!(git_env.lines().any(|line| line.starts_with("PATH=")));

        // install.py: the venv python, in the repository.
        assert_eq!(lab.read("python.argv").trim(), "install.py");
        assert!(same_path(&lab.read("python.cwd"), &destination));
        assert!(same_path(
            &fs::read_to_string(destination.join("install-ran.txt")).unwrap(),
            &destination
        ));
        let venv = lab.env._temp.path().join("venv");
        assert!(
            lab.read("python.env")
                .lines()
                .any(|line| line == format!("VIRTUAL_ENV={}", venv.display())),
            "{}",
            lab.read("python.env")
        );

        // uv: the protected packages are pinned, never installed.
        let uv_log = lab.read("uv.log");
        let uv_lines: Vec<&str> = uv_log.lines().collect();
        assert_eq!(uv_lines.len(), 4, "{uv_log}");
        assert!(same_path(
            uv_lines[0].strip_prefix("CWD ").unwrap(),
            &destination
        ));
        assert_eq!(uv_lines[1], "ARGS pip list --format json");
        let install = uv_lines[3].strip_prefix("ARGS pip install -c ").unwrap();
        assert!(install.ends_with("/constraints.txt six"), "{install}");
        assert_eq!(lab.read("uv.constraints"), "numpy==2.2.6\ntorch==2.10.0\n");

        let logs: Vec<&str> = item.logs().iter().map(String::as_str).collect();
        for expected in [
            "Cloning https://github.com/octo/fixture-node.git",
            "Running install.py",
            "Found requirements.txt at requirements.txt (3 requirement(s))",
            "Pinned protected versions: numpy==2.2.6, torch==2.10.0",
            "[1/3] SKIPPED torch>=2 (protected, installed torch==2.10.0)",
            "[2/3] SKIPPED numpy==1.0 ; python_version > \"3\" (protected, installed numpy==2.2.6)",
            "[3/3] Installing six",
            "install.py is running",
        ] {
            assert!(
                logs.contains(&expected),
                "missing {expected:?} in {logs:#?}"
            );
        }
        assert!(logs.iter().any(|line| line.starts_with("[3/3] OK six (")));

        // NFR-SEC-1: no canary and no registered secret anywhere, but the redaction is visible.
        assert!(!git_env.contains(CANARY));
        assert!(!lab.read("python.env").contains(CANARY));
        assert!(!lab.read("uv.env").contains(CANARY));
        for name in [
            "HF_TOKEN",
            "CIVITAI_TOKEN",
            "RUNPOD_API_KEY",
            "VENDOR_API_KEY",
        ] {
            assert!(!git_env.contains(name), "{name} reached git");
        }
        let everything = format!(
            "{done:?}{seen:?}{}",
            fs::read_to_string(lab.env.state_file()).unwrap()
        );
        assert!(!everything.contains(CANARY));
        assert!(!everything.contains(SECRET));
        assert!(logs.contains(&"leak [REDACTED] end"), "{logs:#?}");
        assert!(logs.iter().any(|line| line.starts_with("ENV PATH=")));
        assert!(seen.iter().any(
            |event| matches!(event, NodeEvent::Log { line, .. } if line == "leak [REDACTED] end")
        ));

        // E3: the same URL again is already installed, and no tool runs.
        let git_calls = lab.read("git.calls");
        let uv_before = lab.read("uv.log");
        let second = jobs.submit_v1(vec![URL.to_owned()]).await.unwrap();
        let again = finished(&jobs, second.id()).await;
        assert_eq!(again.status(), NodeJobStatus::Completed);
        assert_eq!(again.items()[0].status(), NodeItemStatus::AlreadyInstalled);
        assert_eq!(again.items()[0].dependency_method(), None);
        assert_eq!(
            again.items()[0].message(),
            "Custom node 'fixture-node' is already installed."
        );
        assert_eq!(lab.read("git.calls"), git_calls);
        assert_eq!(lab.read("uv.log"), uv_before);

        // The history is on disk and comes back in a new service.
        jobs.shutdown().await;
        let reopened = lab.open(&redactor).await;
        assert_eq!(reopened.list().len(), 2);
        assert_eq!(
            reopened.get(job.id()).unwrap().items()[0].status(),
            NodeItemStatus::Installed
        );
        reopened.shutdown().await;
    }

    #[tokio::test]
    async fn a_failed_clone_names_the_exit_code_and_removes_the_folder_it_created() {
        let lab = Lab::with_git("\necho 'fatal: repository not found' >&2\nexit 3\n");
        let redactor = redactor();
        let jobs = lab.open(&redactor).await;
        let job = jobs.submit_v1(vec![URL.to_owned()]).await.unwrap();
        let done = finished(&jobs, job.id()).await;
        assert_eq!(done.status(), NodeJobStatus::Failed);
        let item = &done.items()[0];
        assert_eq!(item.status(), NodeItemStatus::Failed);
        assert_eq!(
            item.message(),
            "git clone failed with exit code 3: fatal: repository not found"
        );
        assert!(!item.created_dir());
        assert!(!lab.custom_nodes().join(REPO).exists());
        assert!(
            item.logs()
                .iter()
                .any(|line| line == "fatal: repository not found")
        );
        jobs.shutdown().await;
    }

    #[tokio::test]
    async fn tool_failures_are_described_without_leaking_anything() {
        let redactor = redactor();
        let ignore = |_: String| {};

        let lab = Lab::with_git("\nkill -KILL $$\n");
        let error = lab
            .tools(&redactor)
            .clone_repo(URL, REPO, &ignore)
            .await
            .unwrap_err();
        assert_eq!(error.message, "git clone was terminated by a signal");

        let lab = Lab::with_git(&format!("\necho 'token {CANARY} {SECRET}' >&2\nexit 1\n"));
        let error = lab
            .tools(&redactor)
            .clone_repo(URL, REPO, &ignore)
            .await
            .unwrap_err();
        assert_eq!(
            error.message,
            "git clone failed with exit code 1: token [REDACTED] [REDACTED]"
        );

        let mut lab = Lab::new();
        lab.env.config.git = lab.env._temp.path().join("missing").join("git");
        let error = lab
            .tools(&redactor)
            .clone_repo(URL, REPO, &ignore)
            .await
            .unwrap_err();
        assert!(
            error.message.starts_with("Could not start "),
            "{}",
            error.message
        );
        assert!(error.message.contains("git"));
    }

    /// E5 for a job killed in the middle of a clone: the service stops while the real `git`
    /// process is running, and the next start removes the partial folder.
    #[tokio::test]
    async fn a_job_killed_mid_clone_is_failed_and_its_partial_folder_removed_at_the_next_start() {
        let lab = Lab::new();
        fs::write(lab.record.join("git.block"), "").unwrap();
        let redactor = redactor();
        let jobs = lab.open(&redactor).await;
        let job = jobs.submit_v1(vec![URL.to_owned()]).await.unwrap();
        wait_for("git to start", || {
            lab.record.join("git.calls").exists().then_some(())
        })
        .await;
        wait_for("the clone to be logged", || {
            jobs.get(job.id()).filter(|current| {
                current.items()[0]
                    .logs()
                    .iter()
                    .any(|line| line.starts_with("Cloning "))
            })
        })
        .await;
        let running = jobs.get(job.id()).unwrap();
        assert_eq!(running.status(), NodeJobStatus::Running);
        assert!(running.items()[0].created_dir());
        assert!(lab.custom_nodes().join(REPO).is_dir());
        let stored = fs::read_to_string(lab.env.state_file()).unwrap();
        assert!(stored.contains(r#""status":"running""#), "{stored}");
        assert!(stored.contains(r#""created_dir":true"#), "{stored}");

        jobs.shutdown().await;
        drop(jobs);
        // Letting the fake git go now must not finish it: its whole group was killed.
        fs::write(lab.record.join("git.release"), "").unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(
            !lab.record.join("git.done").exists(),
            "git survived the shutdown"
        );

        let reopened = lab.open(&redactor).await;
        let recovered = reopened.get(job.id()).unwrap();
        assert_eq!(recovered.status(), NodeJobStatus::Failed);
        assert_eq!(recovered.message(), INTERRUPTED_MESSAGE);
        assert_eq!(recovered.items()[0].status(), NodeItemStatus::Failed);
        assert_eq!(recovered.items()[0].message(), INTERRUPTED_MESSAGE);
        assert!(!recovered.items()[0].created_dir());
        assert!(!lab.custom_nodes().join(REPO).exists());
        reopened.shutdown().await;
    }

    /// Real `git` over a `file://` repository (FR-BE-NODE-3). Run with
    /// `VJ_REAL_TOOLS=1 cargo test -p infrastructure -- --ignored`.
    #[tokio::test]
    #[ignore = "needs a real git: run with VJ_REAL_TOOLS=1 and --ignored"]
    async fn real_git_clones_a_local_repository_shallowly() {
        if std::env::var("VJ_REAL_TOOLS").as_deref() != Ok("1") {
            eprintln!("skipped: VJ_REAL_TOOLS is not 1");
            return;
        }
        let env = Env::new();
        let source = env._temp.path().join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("README.md"), "fixture").unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                ])
                .args(args)
                .current_dir(&source)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "one"]);
        fs::write(source.join("README.md"), "two").unwrap();
        git(&["commit", "-q", "-am", "two"]);

        let tools = ProcessNodeTools::new(&env.config, Arc::new(Redactor::default()));
        assert_eq!(tools.prepare("cloned").await, Ok(Prepared::Created));
        let lines = Mutex::new(Vec::new());
        let log = |line: String| lines.lock().unwrap().push(line);
        let url = format!("file://{}", source.display());
        tools.clone_repo(&url, "cloned", &log).await.unwrap();
        let cloned = env.config.custom_nodes_dir.join("cloned");
        assert_eq!(fs::read_to_string(cloned.join("README.md")).unwrap(), "two");
        assert!(cloned.join(".git").exists());
        let count = std::process::Command::new("git")
            .args(["rev-list", "--count", "HEAD"])
            .current_dir(&cloned)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&count.stdout).trim(),
            "1",
            "depth 1"
        );
        assert_eq!(
            tools.prepare("cloned").await,
            Ok(Prepared::AlreadyInstalled)
        );
        tools.remove("cloned").await.unwrap();
        assert!(!cloned.exists());
    }
}
