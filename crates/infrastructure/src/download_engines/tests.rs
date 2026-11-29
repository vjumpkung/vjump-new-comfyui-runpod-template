use std::{
    fs, net::TcpListener as StdTcpListener, os::unix::fs::PermissionsExt, path::Path,
    sync::Mutex as StdMutex,
};

use tempfile::tempdir;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

use super::*;

const CANARY: &str = "canary-token-0123456789abcdef";
const SIZE: usize = 4 * 1024 * 1024;

fn free_port() -> u16 {
    StdTcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn engines(aria: PathBuf, port: u16, hf: PathBuf, drive: PathBuf) -> ManagedDownloader {
    ManagedDownloader::start_with(
        3,
        aria,
        port,
        hf,
        "/bin/sh".into(),
        drive,
        Arc::new(Redactor::default()),
    )
    .unwrap()
}

fn request(
    dir: &Path,
    job: u64,
    source: TransferSource,
    observed: Arc<StdMutex<Vec<Progress>>>,
) -> TransferRequest {
    TransferRequest {
        job_id: JobId::new(job),
        staging_dir: dir.to_owned(),
        output_path: dir.join("output.bin"),
        resume: false,
        source,
        report_progress: Arc::new(move |progress| observed.lock().unwrap().push(progress)),
    }
}

fn stub(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

async fn wait_until(mut predicate: impl FnMut() -> bool) {
    timeout(Duration::from_secs(10), async {
        while !predicate() {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn local_subprocesses_publish_progress_and_pause_hf_from_zero() {
    let work = tempdir().unwrap();
    let hf = work.path().join("hf");
    let drive = work.path().join("drive.sh");
    let hf_staging = work.path().join("hf-job");
    let drive_staging = work.path().join("drive-job");
    fs::create_dir(&hf_staging).unwrap();
    fs::create_dir(&drive_staging).unwrap();
    stub(
        &hf,
        r#"#!/bin/sh
set -eu
test "$HF_TOKEN" = canary-token-0123456789abcdef
test "$HF_ENDPOINT" = https://huggingface.co
test "$1" = download
test "$2" = --revision=main
test "$3" = --local-dir
test "$5" = --repo-type=dataset
test "$6" = --
test "$7" = test/repo
test "$8" = nested/file
path="$4/.cache/huggingface/download"
mkdir -p "$path" "$4/nested"
test ! -e "$path/file.incomplete"
printf '%s' partial >"$path/file.incomplete"
printf '%s\n' "$HF_TOKEN" >&2
sleep 1
printf '%s' final >"$4/nested/file"
"#,
    );
    stub(
        &drive,
        r#"#!/bin/sh
set -eu
test "$#" -eq 2
test "$1" = download
test -z "${HF_TOKEN:-}"
IFS= read -r url
test "$url" = 'https://drive.google.com/uc?id=fixture&resourcekey=private'
printf '@vj-gdown {"done":3,"total":6}\n'
sleep 1
printf payload >"$2"
"#,
    );
    // aria2 need not be installed for the subprocess engines to run.
    let adapter = engines(work.path().join("missing-aria2"), free_port(), hf, drive);
    let observed = Arc::new(StdMutex::new(Vec::new()));
    let hf_source = TransferSource::HuggingFace {
        repo: "test/repo".into(),
        revision: "main".into(),
        path: "nested/file".into(),
        repo_type: Some("dataset".into()),
        url: "https://huggingface.co/datasets/test/repo/resolve/main/nested/file".into(),
        token: Some(CANARY.into()),
    };
    let transfer = adapter
        .start_transfer(request(&hf_staging, 1, hf_source.clone(), observed.clone()))
        .await
        .unwrap();
    let polling = tokio::spawn({
        let transfer = transfer.clone();
        async move { transfer.wait().await }
    });
    wait_until(|| {
        observed
            .lock()
            .unwrap()
            .iter()
            .any(|sample| sample.estimated && sample.bytes_done == 7)
    })
    .await;
    transfer.stop(StopTransfer::Pause).await.unwrap();
    polling.abort();
    assert!(!hf_staging.join("output.bin").exists());
    let restarted = adapter
        .start_transfer(request(&hf_staging, 1, hf_source, observed.clone()))
        .await
        .unwrap();
    assert_eq!(restarted.wait().await, Ok(EngineKind::Hf));
    assert_eq!(fs::read(hf_staging.join("output.bin")).unwrap(), b"final");

    let drive = adapter
        .start_transfer(request(
            &drive_staging,
            2,
            TransferSource::GoogleDrive {
                url: "https://drive.google.com/uc?id=fixture&resourcekey=private".into(),
            },
            observed.clone(),
        ))
        .await
        .unwrap();
    assert_eq!(drive.wait().await, Ok(EngineKind::Gdown));
    assert_eq!(
        fs::read(drive_staging.join("output.bin")).unwrap(),
        b"payload"
    );
    assert!(
        observed
            .lock()
            .unwrap()
            .iter()
            .any(|sample| !sample.estimated
                && sample.bytes_done == 3
                && sample.bytes_total == Some(6))
    );
    adapter.shutdown().await;
}

#[tokio::test]
async fn aria2_keeps_control_on_pause_and_recovers_active_jobs_after_daemon_death() {
    if Command::new("aria2c")
        .arg("--version")
        .output()
        .await
        .is_err()
    {
        eprintln!("aria2c unavailable for the local fixture");
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let url = format!("http://{}/fixture", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(serve_payload(socket));
        }
    });

    let work = tempdir().unwrap();
    let port = free_port();
    let adapter = engines(
        "aria2c".into(),
        port,
        work.path().join("no-hf"),
        work.path().join("no-drive"),
    );
    let observed = Arc::new(StdMutex::new(Vec::new()));
    let source = TransferSource::Aria2 {
        url,
        hf_bearer: None,
        signed: false,
    };
    let first = adapter
        .start_transfer(request(work.path(), 1, source.clone(), observed.clone()))
        .await
        .unwrap();
    let waiting = tokio::spawn({
        let first = first.clone();
        async move { first.wait().await }
    });
    wait_until(|| {
        observed
            .lock()
            .unwrap()
            .iter()
            .any(|sample| sample.bytes_done > 0)
    })
    .await;
    first.stop(StopTransfer::Pause).await.unwrap();
    waiting.abort();
    assert!(work.path().join("output.bin.aria2").is_file());

    let (old_pid, old_config) = adapter.aria2.fixture_process().await;
    let old_secret = fs::read_to_string(&old_config).unwrap();
    assert_eq!(
        fs::metadata(&old_config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        old_secret.trim().strip_prefix("rpc-secret=").unwrap().len(),
        64
    );
    #[cfg(target_os = "linux")]
    assert!(
        !fs::read(format!("/proc/{old_pid}/cmdline"))
            .unwrap()
            .windows(64)
            .any(|part| {
                part == old_secret
                    .trim()
                    .strip_prefix("rpc-secret=")
                    .unwrap()
                    .as_bytes()
            })
    );
    let rpc = Client::new()
        .post(format!("http://127.0.0.1:{port}/jsonrpc"))
        .json(
            &serde_json::json!({"jsonrpc":"2.0", "id":1, "method":"aria2.getVersion", "params":[]}),
        )
        .send()
        .await
        .unwrap();
    assert!(
        rpc.json::<serde_json::Value>()
            .await
            .unwrap()
            .get("error")
            .is_some()
    );

    let mut resumed = request(work.path(), 1, source, observed);
    resumed.resume = true;
    let transfer = adapter.start_transfer(resumed).await.unwrap();
    assert_eq!(
        unsafe { libc::kill(i32::try_from(old_pid).unwrap(), libc::SIGKILL) },
        0
    );
    assert_eq!(
        timeout(Duration::from_secs(20), transfer.wait())
            .await
            .unwrap(),
        Ok(EngineKind::Aria2)
    );
    let (new_pid, new_config) = adapter.aria2.fixture_process().await;
    assert_ne!(old_pid, new_pid);
    assert_ne!(old_secret, fs::read_to_string(&new_config).unwrap());
    assert!(!old_config.exists());
    assert_eq!(
        fs::read(work.path().join("output.bin")).unwrap(),
        vec![42u8; SIZE]
    );
    assert!(!work.path().join("output.bin.aria2").exists());
    adapter.shutdown().await;
    assert!(!new_config.exists());
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    server.abort();
}

async fn serve_payload(socket: TcpStream) {
    let mut socket = BufReader::new(socket);
    let mut lines = (&mut socket).lines();
    let request = match lines.next_line().await {
        Ok(Some(line)) => line,
        _ => return,
    };
    let mut range = None;
    while let Ok(Some(line)) = lines.next_line().await {
        if line.is_empty() {
            break;
        }
        let line = line.to_ascii_lowercase();
        if let Some((start, end)) = line
            .strip_prefix("range: bytes=")
            .and_then(|range| range.split_once('-'))
            && let Ok(start) = start.parse::<usize>()
        {
            range = Some((
                start,
                end.parse::<usize>().unwrap_or(SIZE - 1).min(SIZE - 1),
            ));
        }
    }
    let (start, end) = range.unwrap_or((0, SIZE - 1));
    let length = end + 1 - start;
    let header = if range.is_some() {
        format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{SIZE}\r\n")
    } else {
        "HTTP/1.1 200 OK\r\n".to_owned()
    };
    let response = format!(
        "{header}Content-Length: {length}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
    );
    let mut socket = socket.into_inner();
    if socket.write_all(response.as_bytes()).await.is_err() || request.starts_with("HEAD ") {
        return;
    }
    let chunk = [42; 16 * 1024];
    let mut remaining = length;
    while remaining > 0 {
        let take = remaining.min(chunk.len());
        if socket.write_all(&chunk[..take]).await.is_err() {
            return;
        }
        remaining -= take;
        sleep(Duration::from_millis(12)).await;
    }
}
