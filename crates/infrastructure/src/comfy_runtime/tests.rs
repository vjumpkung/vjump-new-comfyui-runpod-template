use std::sync::atomic::{AtomicBool, Ordering};

use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;

fn settings(dir: &TempDir, port: u16) -> RuntimeSettings {
    RuntimeSettings {
        cwd: dir.path().to_owned(),
        command: "sleep 30".to_owned(),
        program_log: dir.path().join("program.log"),
        port,
        ready_timeout: Duration::from_secs(12),
        autorestart: false,
    }
}

async fn listener() -> TcpListener {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap()
}

async fn until(
    runtime: &ComfyRuntime,
    predicate: impl Fn(&RuntimeStatus) -> bool,
) -> RuntimeStatus {
    time::timeout(Duration::from_secs(8), async {
        loop {
            let status = runtime.snapshot();
            if predicate(&status) {
                return status;
            }
            time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("runtime did not transition: {:?}", runtime.snapshot()))
}

#[tokio::test]
async fn holds_maintenance_during_actions_and_adopts_after_handle_drop() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("process.pid");
    let socket = listener().await;
    let port = socket.local_addr().unwrap().port();
    let events = Arc::new(RwLock::new(Vec::new()));
    let status_events = Arc::clone(&events);
    let runtime = ComfyRuntime::with_pid_file(
        settings(&dir, port),
        file.clone(),
        Vec::new,
        move |status| {
            status_events.write().unwrap().push(status.state);
        },
    )
    .await
    .unwrap();
    assert_eq!(runtime.snapshot().state, RuntimeState::External);
    assert_eq!(runtime.stop().await, Err(ActionError::ExternalRuntime));
    assert_eq!(runtime.start().await, Err(ActionError::ExternalRuntime));
    drop(socket);

    let permit = runtime.try_maintenance().unwrap();
    assert_eq!(runtime.start().await, Err(ActionError::Busy));
    assert_eq!(
        permit.restart().await.unwrap().state,
        RuntimeState::Starting
    );
    let first = until(&runtime, |status| status.pid.is_some())
        .await
        .pid
        .unwrap();
    assert!(file.is_file());
    assert_eq!(
        runtime.restart().await.unwrap().state,
        RuntimeState::Stopping
    );
    let replacement = until(&runtime, |status| {
        status.pid.is_some_and(|pid| pid != first)
    })
    .await;
    assert!(events.read().unwrap().windows(3).any(|states| states
        == [
            RuntimeState::Stopping,
            RuntimeState::Stopped,
            RuntimeState::Starting,
        ]));
    drop(runtime);

    let runtime = ComfyRuntime::with_pid_file(settings(&dir, port), file.clone(), Vec::new, |_| {})
        .await
        .unwrap();
    assert_eq!(runtime.snapshot().pid, replacement.pid);
    assert_eq!(runtime.stop().await.unwrap().state, RuntimeState::Stopping);
    until(&runtime, |status| status.state == RuntimeState::Stopped).await;
    assert!(!file.exists());
    let pid = i32::try_from(replacement.pid.unwrap()).unwrap();
    // SAFETY: The fixture's original parent is still this test process. Reap only its PID.
    assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) }, pid);
}

#[tokio::test]
async fn readiness_requires_http_200_from_system_stats() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("process.pid");
    let socket = listener().await;
    let address = socket.local_addr().unwrap();
    drop(socket);
    let runtime =
        ComfyRuntime::with_pid_file(settings(&dir, address.port()), file, Vec::new, |_| {})
            .await
            .unwrap();
    runtime.start().await.unwrap();
    until(&runtime, |status| status.pid.is_some()).await;

    let socket = TcpListener::bind(address).await.unwrap();
    let ready = Arc::new(AtomicBool::new(false));
    let (observed, mut observations) = tokio::sync::mpsc::unbounded_channel();
    let http_ready = Arc::clone(&ready);
    let server = tokio::spawn(async move {
        loop {
            let (mut connection, _) = socket.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                if connection.read(&mut byte).await.unwrap() == 0 {
                    break;
                }
                request.push(byte[0]);
            }
            assert!(request.starts_with(b"GET /system_stats HTTP/1.1\r\n"));
            let response: &[u8] = if http_ready.load(Ordering::Relaxed) {
                b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            } else {
                b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
            };
            connection.write_all(response).await.unwrap();
            observed.send(()).unwrap();
        }
    });
    time::timeout(Duration::from_secs(4), observations.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(runtime.snapshot().state, RuntimeState::Starting);
    ready.store(true, Ordering::Relaxed);
    until(&runtime, |status| status.state == RuntimeState::Running).await;
    server.abort();
    runtime.stop().await.unwrap();
    until(&runtime, |status| status.state == RuntimeState::Stopped).await;
}

#[tokio::test]
async fn a_held_maintenance_permit_blocks_runtime_actions_and_a_node_job_waits_for_it() {
    use application::custom_nodes::MaintenanceGate;

    use crate::{
        custom_nodes::{
            ComfyMaintenance, NodeJobs,
            tests::{Env, FakeWorkspace, finished, url},
        },
        shared::redact::Redactor,
    };

    let dir = tempfile::tempdir().unwrap();
    let socket = listener().await;
    let port = socket.local_addr().unwrap().port();
    drop(socket);
    std::fs::write(
        dir.path().join("fixture.py"),
        r#"
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import signal
import sys
import time

class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, _format, *_args):
        # An unprivileged test runner cannot open /proc/1/fd/1 for the log pipe.
        pass

def stop(_signal, _frame):
    time.sleep(0.4)
    sys.exit(0)

signal.signal(signal.SIGTERM, stop)
ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), QuietHandler).serve_forever()
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("system_stats"), "{}").unwrap();
    let mut options = settings(&dir, port);
    options.command = format!("python3 fixture.py {port}");
    let runtime = ComfyRuntime::with_pid_file(options, dir.path().join("p.pid"), Vec::new, |_| {})
        .await
        .unwrap();

    let permit = runtime.maintenance().await;
    assert_eq!(runtime.start().await, Err(ActionError::Busy));
    assert_eq!(runtime.stop().await, Err(ActionError::Busy));
    assert_eq!(runtime.restart().await, Err(ActionError::Busy));

    let env = Env::new();
    let workspace = FakeWorkspace::new(&env.config, &[]);
    let jobs = NodeJobs::open(
        env.config.clone(),
        workspace.clone(),
        Arc::new(ComfyMaintenance::new(runtime.clone())),
        Arc::new(Redactor::default()),
    )
    .await
    .unwrap();
    let job = jobs.submit_v1(vec![url("gated")]).await.unwrap();
    time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        jobs.get(job.id()).unwrap().status(),
        domain::custom_nodes::NodeJobStatus::Queued,
        "the job waits for the gate while it is held"
    );
    assert!(workspace.calls().is_empty());

    drop(permit);
    let done = finished(&jobs, job.id()).await;
    assert_eq!(
        done.status(),
        domain::custom_nodes::NodeJobStatus::Completed
    );
    assert!(
        !done.restarted(),
        "ComfyUI was not running, so it is not restarted"
    );
    assert!(
        runtime.try_maintenance().is_ok(),
        "the job released the gate"
    );
    // The gate adapter reports the lifecycle and restarts under the permit it holds.
    let gate = ComfyMaintenance::new(runtime.clone());
    let session = gate.acquire().await;
    assert!(!session.is_running());
    assert_eq!(runtime.start().await, Err(ActionError::Busy));
    session.restart().await.unwrap();
    let started = until(&runtime, |status| status.state == RuntimeState::Running).await;

    let job = jobs
        .submit_v1(vec![url("restart-after-install")])
        .await
        .unwrap();
    let done = finished(&jobs, job.id()).await;
    assert!(done.restarted(), "{}", done.message());
    let replacement = runtime.snapshot();
    assert!(replacement.pid.is_some());
    assert_ne!(
        replacement.pid, started.pid,
        "the job waits for the new process"
    );
    assert_eq!(
        until(&runtime, |status| status.state == RuntimeState::Running)
            .await
            .pid,
        replacement.pid
    );
    jobs.shutdown().await;

    runtime.stop().await.unwrap();
    until(&runtime, |status| status.state == RuntimeState::Stopped).await;
}
