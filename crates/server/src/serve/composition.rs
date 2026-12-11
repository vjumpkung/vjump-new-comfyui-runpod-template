//! Wires the PH2 runtime, system, log and event adapters to both listeners.

use std::sync::Arc;

use application::health::{BuildInfo, GetHealth};
use axum::Router;
use contracts::v1::{TunnelState, TunnelUpdate, WsEvent};
use infrastructure::{
    comfy_api::ComfyApi,
    comfy_runtime::{ComfyRuntime, RuntimeSettings},
    config::Config,
    download_queue::DownloadQueue,
    program_log::ProgramLog,
    shared::redact::Redactor,
    system::{Service, System, SystemOptions},
    tunnels::{self, Tunnels},
};
use tokio::{
    sync::{broadcast, watch},
    task::JoinHandle,
};

use crate::http::{
    AppState, access, diagnostics, legacy, loopback_runtime_routes, loopback_with_routes, mcp,
    public_runtime_routes, public_with_access, runtime, system,
    ws::{QUEUE_CAPACITY, WsHub},
};

use super::{acquisition, nodes};

pub(super) struct Routes {
    pub public: Router,
    pub loopback: Router,
    pub hub: WsHub,
    pub log_task: JoinHandle<()>,
    pub acquisition_task: JoinHandle<Result<(), String>>,
    pub nodes_task: JoinHandle<()>,
}

pub(super) async fn build(
    config: Config,
    build: BuildInfo,
    redactor: Arc<Redactor>,
    stop: watch::Receiver<bool>,
) -> Result<Routes, String> {
    let access = access::Access::new(
        config
            .manager_auth_token
            .as_ref()
            .map(|token| token.expose()),
    );
    if !access.enabled() && config.runpod_pod_id.is_empty() && config.services.has_vast_identity {
        tracing::warn!(
            "the VastAI resource manager is exposed to the internet without authentication"
        );
    }
    let (events, _) = broadcast::channel(QUEUE_CAPACITY);
    let log = Arc::new(ProgramLog::new(
        config.runtime.program_log.clone(),
        Arc::clone(&redactor),
    ));
    let runtime = create_runtime(&config, &log, &events).await?;
    let acquisition = acquisition::start(
        &config,
        Arc::clone(&redactor),
        stop.clone(),
        events.clone(),
        access.enabled(),
    )
    .await?;
    let nodes = nodes::start(
        &config,
        Arc::clone(&redactor),
        runtime.clone(),
        stop.clone(),
        events.clone(),
    )
    .await?;
    let system = start_system(&config, &build, &stop, &events);
    let tunnel_events = events.clone();
    let tunnels = Tunnels::start(
        config.services.tunnels_enabled,
        config.services.tunnel_ports,
        stop.clone(),
        move |update| {
            emit(
                &tunnel_events,
                WsEvent::TunnelUpdated(present_tunnel(update)),
            );
        },
    );
    let runtime_snapshot = runtime.clone();
    let system_client = system.clone();
    let hub = WsHub::new(
        build.version.clone(),
        access.enabled(),
        Arc::clone(&log),
        move || runtime::present(runtime_snapshot.snapshot()),
        stop.clone(),
        events,
    )
    .with_client_guard(move || system_client.connect_client());
    let mcp_routes = mcp_routes(
        config.runtime.port,
        &runtime,
        &system,
        &acquisition.queue,
        &stop,
    )?;
    let log_hub = hub.clone();
    let log_pump = Arc::clone(&log);
    let log_task = tokio::spawn(async move {
        log_pump
            .run(stop, move |lines| log_hub.publish_log_lines(lines))
            .await;
    });

    let runtime_snapshot = runtime.clone();
    let system_snapshot = system.clone();
    let runpod_id = config.runpod_pod_id;
    let common = Arc::new(AppState::new(GetHealth::new(build), move || {
        legacy::present(
            system_snapshot.snapshot(),
            runtime_snapshot.snapshot().state,
            &runpod_id,
        )
    }));
    let access_routes = access::routes(
        access.clone(),
        runtime.clone(),
        system.clone(),
        tunnels.clone(),
    );
    let diagnostics_routes = diagnostics::routes(diagnostics::Diagnostics {
        log_path: config.log_path,
        log: log.clone(),
        system: system.clone(),
        runtime: runtime.clone(),
        downloads: acquisition.queue,
        nodes: nodes.jobs,
        redactor,
    });
    let public = public_with_access(
        Arc::clone(&common),
        config.web_dist,
        public_runtime_routes(runtime.clone(), log, hub.clone())
            .merge(system::routes(system, tunnels))
            .merge(acquisition.public)
            .merge(nodes.public)
            .merge(diagnostics_routes)
            .merge(access_routes)
            .merge(mcp_routes),
        access,
    );
    let loopback = loopback_with_routes(
        common,
        loopback_runtime_routes(runtime)
            .merge(acquisition.loopback)
            .merge(nodes.loopback),
    );
    Ok(Routes {
        public,
        loopback,
        hub,
        log_task,
        acquisition_task: acquisition.task,
        nodes_task: nodes.task,
    })
}

/// `POST /mcp`: the client for the loopback ComfyUI plus the handles its tools read.
fn mcp_routes(
    comfy_port: u16,
    runtime: &ComfyRuntime,
    system: &System,
    downloads: &DownloadQueue,
    stop: &watch::Receiver<bool>,
) -> Result<Router, String> {
    let comfy = ComfyApi::new(comfy_port)
        .map_err(|error| format!("cannot initialize the ComfyUI client: {error}"))?;
    let runtime = runtime.clone();
    let system = system.clone();
    Ok(mcp::routes(mcp::Mcp {
        comfy: Arc::new(comfy),
        runtime: Arc::new(move || runtime.snapshot().state),
        comfy_url: Arc::new(move || {
            system
                .snapshot()
                .links(&[])
                .into_iter()
                .find(|link| link.service == Service::Comfyui)
                .and_then(|link| link.url)
        }),
        downloads: downloads.clone(),
        stop: stop.clone(),
    }))
}

async fn create_runtime(
    config: &Config,
    log: &Arc<ProgramLog>,
    events: &broadcast::Sender<Arc<WsEvent>>,
) -> Result<ComfyRuntime, String> {
    let log = Arc::clone(log);
    let events = events.clone();
    let runtime = &config.runtime;
    ComfyRuntime::new(
        RuntimeSettings {
            cwd: runtime.comfy_path.clone(),
            command: runtime.command.clone(),
            program_log: runtime.program_log.clone(),
            port: runtime.port,
            ready_timeout: runtime.ready_timeout,
            autorestart: runtime.autorestart,
        },
        move || {
            log.snapshot(None, Some(50))
                .lines
                .into_iter()
                .map(|line| line.text)
                .collect()
        },
        move |status| {
            emit(
                &events,
                WsEvent::RuntimeStatus(runtime::present(status.clone())),
            )
        },
    )
    .await
    .map_err(|error| format!("cannot initialize the ComfyUI supervisor: {error}"))
}

fn start_system(
    config: &Config,
    build: &BuildInfo,
    stop: &watch::Receiver<bool>,
    events: &broadcast::Sender<Arc<WsEvent>>,
) -> System {
    let events = events.clone();
    let services = &config.services;
    System::start(
        SystemOptions {
            runpod_pod_id: config.runpod_pod_id.clone(),
            has_vast_identity: services.has_vast_identity,
            public_ip: services.public_ip,
            vast_ports: services.vast_ports.clone(),
            comfy_url: services.comfy_url.clone(),
            jupyter_url: services.jupyter_url.clone(),
            comfy_port: config.runtime.port,
            jupyter_port: services.jupyter_port,
            manager_port: config.port,
            comfy_path: config.runtime.comfy_path.clone(),
            manager_version: build.version.clone(),
            manager_commit: build.commit.clone(),
            image_tag: option_env!("IMAGE_TAG")
                .filter(|tag| !tag.is_empty())
                .map(str::to_owned),
        },
        stop.clone(),
        move |snapshot| {
            emit(
                &events,
                WsEvent::SystemUpdated(system::present_update(snapshot)),
            )
        },
    )
}

fn present_tunnel(update: tunnels::TunnelUpdate) -> TunnelUpdate {
    TunnelUpdate {
        port: update.port,
        state: match update.state {
            tunnels::TunnelState::Starting => TunnelState::Starting,
            tunnels::TunnelState::Up => TunnelState::Up,
            tunnels::TunnelState::Down => TunnelState::Down,
        },
        url: update.url,
    }
}

fn emit(sender: &broadcast::Sender<Arc<WsEvent>>, event: WsEvent) {
    let _ = sender.send(Arc::new(event));
}
