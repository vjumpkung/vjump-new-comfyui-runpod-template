use std::future;

use tokio::sync::mpsc;

use super::*;

#[test]
fn links_honor_overrides_then_platform_then_same_host() {
    let options = SystemOptions {
        runpod_pod_id: "pod-123".to_owned(),
        has_vast_identity: true,
        public_ip: Some("2001:db8::1".parse().unwrap()),
        vast_ports: BTreeMap::from([(8188, 28188), (9888, 29888)]),
        comfy_url: Some("https://comfy.example.test/ui".to_owned()),
        jupyter_port: 9888,
        ..SystemOptions::default()
    };
    let snapshot = System::new(options.clone()).snapshot();
    assert_eq!(snapshot.platform, Platform::RunPod);
    assert_eq!(snapshot.secure_hint, SecureHint::Https);
    let links = snapshot.links(&[]);
    assert_eq!(links[0].url.as_deref(), options.comfy_url.as_deref());
    assert_eq!(
        links[1].url.as_deref(),
        Some("https://pod-123-9888.proxy.runpod.net")
    );
    assert_eq!(links[2].port, 8000);
    assert_eq!(links[3].port, 3001);

    let snapshot = System::new(SystemOptions {
        runpod_pod_id: String::new(),
        ..options
    })
    .snapshot();
    assert_eq!(snapshot.platform, Platform::Vast);
    let tunnel = ServiceLink {
        service: Service::Tunnel,
        label: "Cloudflare tunnel (8188)".to_owned(),
        port: 8188,
        url: Some("https://fixture.trycloudflare.com".to_owned()),
        kind: LinkKind::Absolute,
    };
    let links = snapshot.links(std::slice::from_ref(&tunnel));
    assert_eq!(
        links[0].url.as_deref(),
        Some("https://comfy.example.test/ui")
    );
    assert_eq!(links[1].url.as_deref(), Some("http://[2001:db8::1]:29888"));
    assert_eq!(links[2].kind, LinkKind::SameHost);
    assert!(links[2].url.is_none());
    assert_eq!(links[4], tunnel);
}

#[test]
fn vast_identity_does_not_imply_a_port_mapping() {
    let snapshot = System::new(SystemOptions {
        has_vast_identity: true,
        vast_ports: BTreeMap::from([(8188, 28188)]),
        ..SystemOptions::default()
    })
    .snapshot();
    assert_eq!(snapshot.platform, Platform::Vast);
    assert!(
        snapshot
            .links(&[])
            .iter()
            .all(|link| link.kind == LinkKind::SameHost)
    );

    let snapshot = System::new(SystemOptions {
        public_ip: Some("203.0.113.8".parse().unwrap()),
        comfy_port: 18188,
        ..SystemOptions::default()
    })
    .snapshot();
    assert_eq!(snapshot.platform, Platform::Local);
    assert_eq!(snapshot.links(&[])[0].port, 18188);
    assert_eq!(snapshot.torch.state, TorchState::Pending);
}

#[test]
fn parses_gpu_rows_and_cuda_driver_from_smi_fixtures() {
    let gpus = parse_smi_rows(
        b"0, NVIDIA RTX 4090, 24564, 2548, 590.44.01\r\n\
          3, \"NVIDIA GPU, revision 2\", 8192, 0, 590.44.01\n",
    )
    .unwrap();
    assert_eq!(gpus.len(), 2);
    assert_eq!(gpus[0].driver, "590.44.01");
    assert_eq!(gpus[0].vram_total, 24564 * 1024 * 1024);
    assert_eq!(gpus[0].vram_used, 2548 * 1024 * 1024);
    assert_eq!(gpus[1].index, 3);
    assert_eq!(gpus[1].name, "NVIDIA GPU, revision 2");
    assert!(parse_smi_rows(b"0, NVIDIA GPU, corrupt, 0, 590.44.01").is_none());
    assert!(parse_smi_rows(b"").unwrap().is_empty());
    assert_eq!(
        parse_smi_cuda(b"| NVIDIA-SMI 590.44.01     CUDA UMD Version: 13.1 |").as_deref(),
        Some("13.1")
    );
    assert_eq!(
        parse_smi_cuda(b"| NVIDIA-SMI 580.65.06     CUDA Version: 13.0 |").as_deref(),
        Some("13.0")
    );
    assert!(parse_smi_cuda(b"CUDA Version: N/A").is_none());
}

#[test]
fn parses_torch_and_commit_fixtures() {
    let cpu = parse_torch(
        br#"diagnostic on stdout
{"cuda_available":false,"torch_version":"2.10.0","cuda_version":null,"device_name":null}
"#,
    )
    .unwrap();
    assert_eq!(cpu.state, TorchState::Ok);
    assert_eq!(cpu.cuda_available, Some(false));
    assert!(cpu.device_name.is_none());
    let gpu = parse_torch(br#"{"cuda_available":true,"torch_version":"2.10.0+cu130","cuda_version":"13.0","device_name":"NVIDIA RTX 4090"}"#).unwrap();
    assert_eq!(gpu.device_name.as_deref(), Some("NVIDIA RTX 4090"));
    assert_eq!(gpu.cuda_version.as_deref(), Some("13.0"));
    assert!(parse_torch(b"{\"torch_version\":\"2.10.0\"}").is_none());
    assert_eq!(
        parse_git_commit(b"306ff2b6d30b3655c043a7e5c6fe67bda3ec2f63\t1700000000\n"),
        Some((
            "306ff2b6d30b3655c043a7e5c6fe67bda3ec2f63".to_owned(),
            1_700_000_000_000
        )),
    );
    assert!(parse_git_commit(b"306ff2b\tnot-a-date\n").is_none());
}

#[test]
fn retains_last_good_gpu_and_disk_through_transient_errors() {
    let mut snapshot = System::new(SystemOptions::default()).snapshot();
    snapshot.update_hardware(None, [None, None]);
    assert!(snapshot.gpus.is_empty());
    assert_eq!(snapshot.gpu_reason, Some(GpuReason::NoGpu));

    let gpus = parse_smi_rows(b"0, Fixture GPU, 1024, 2, 580.65.06").unwrap();
    let disk = Disk {
        mount: VOLUME.to_owned(),
        free: 1,
        total: 2,
    };
    snapshot.update_hardware(
        Some(GpuSample {
            gpus: gpus.clone(),
            cuda_driver: Some("13.0".to_owned()),
            from_nvml: true,
        }),
        [Some(disk.clone()), None],
    );
    snapshot.update_hardware(None, [None, None]);
    assert_eq!(snapshot.gpus, gpus);
    assert_eq!(snapshot.disks, [disk]);
    assert_eq!(snapshot.cuda_driver.as_deref(), Some("13.0"));
    assert!(snapshot.nvml_gpu_detected);
    assert!(snapshot.gpu_reason.is_none());

    snapshot.update_hardware(
        Some(GpuSample {
            gpus: Vec::new(),
            cuda_driver: None,
            from_nvml: true,
        }),
        [None, None],
    );
    assert_eq!(snapshot.gpu_reason, Some(GpuReason::NoGpu));
    assert!(!snapshot.nvml_gpu_detected);
    assert!(snapshot.cuda_driver.is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn reports_available_and_total_bytes_for_a_fixture_directory() {
    let dir = tempfile::tempdir().unwrap();
    let disk = probe_disk(dir.path()).unwrap();
    assert!(disk.total > 0);
    assert!(disk.free <= disk.total);
    assert!(probe_disk(&dir.path().join("not-mounted")).is_none());
}

/// Real NVML on an NVIDIA host: repeated probes must not leak eventfds. Run with
/// `VJ_REAL_TOOLS=1 cargo test -p infrastructure -- --ignored`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs an NVIDIA GPU: VJ_REAL_TOOLS=1 --ignored"]
fn repeated_nvml_probes_do_not_leak_eventfds() {
    if std::env::var("VJ_REAL_TOOLS").as_deref() != Ok("1") {
        eprintln!("skipped: VJ_REAL_TOOLS is not 1");
        return;
    }
    fn eventfds() -> usize {
        std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
            .filter(|target| target.to_str() == Some("anon_inode:[eventfd]"))
            .count()
    }
    if probe_nvml().is_none() {
        eprintln!("skipped: NVML is not available");
        return;
    }
    let before = eventfds();
    for _ in 0..30 {
        probe_nvml();
    }
    let growth = eventfds().saturating_sub(before);
    assert!(growth < 5, "eventfds grew by {growth} over 30 probes");
}

#[tokio::test(start_paused = true)]
async fn refreshes_hardware_only_at_startup_and_while_clients_are_connected() {
    let system = System::new(SystemOptions::default());
    let (sample_tx, mut samples) = mpsc::unbounded_channel();
    let worker = tokio::spawn(poll_hardware(system.clients.subscribe(), move || {
        sample_tx.send(()).unwrap();
        future::ready(())
    }));
    samples.recv().await.unwrap();
    time::advance(REFRESH).await;
    tokio::task::yield_now().await;
    assert!(samples.try_recv().is_err());

    let first = system.connect_client();
    let second = system.connect_client();
    drop(first);
    time::advance(REFRESH).await;
    samples.recv().await.unwrap();
    drop(second);

    time::advance(REFRESH).await;
    tokio::task::yield_now().await;
    assert!(samples.try_recv().is_err());
    worker.abort();
}

#[tokio::test(start_paused = true)]
async fn coalesces_telemetry_updates_while_cache_is_current() {
    let (system, cache) = System::channels(&SystemOptions::default());
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let worker = tokio::spawn(relay_updates(
        system.cache.clone(),
        system.snapshot(),
        move |update| {
            event_tx.send(update).unwrap();
        },
    ));

    cache.send_modify(|snapshot| {
        snapshot.disks.push(Disk {
            mount: VOLUME.to_owned(),
            free: 5,
            total: 10,
        })
    });
    assert_eq!(events.recv().await.unwrap().disks[0].free, 5);
    cache.send_modify(|snapshot| snapshot.disks[0].free = 4);
    tokio::task::yield_now().await;
    cache.send_modify(|snapshot| {
        snapshot.disks[0].free = 3;
        snapshot.torch = Torch::with_state(TorchState::Failed);
    });
    assert_eq!(system.snapshot().torch.state, TorchState::Failed);
    time::advance(REFRESH - Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert!(events.try_recv().is_err());
    time::advance(Duration::from_secs(1)).await;
    let update = events.recv().await.unwrap();
    assert_eq!(update.disks[0].free, 3);
    assert_eq!(update.torch.state, TorchState::Failed);

    cache.send_modify(|snapshot| snapshot.versions.python = Some("3.12.0".to_owned()));
    time::advance(REFRESH).await;
    tokio::task::yield_now().await;
    assert!(events.try_recv().is_err());
    worker.abort();
}
