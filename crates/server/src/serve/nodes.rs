//! Composes the custom-node job service and relays its events to the v1 WebSocket hub.

use std::sync::Arc;

use axum::Router;
use contracts::v1::{Resync, ResyncReason, WsEvent};
use infrastructure::{
    comfy_runtime::ComfyRuntime,
    config::Config,
    custom_nodes::{
        ComfyMaintenance, InstalledNodes, NodeEvent, NodeJobs, NodesConfig, ProcessNodeTools,
    },
    shared::redact::Redactor,
};
use tokio::{
    sync::{broadcast, watch},
    task::JoinHandle,
};

use crate::http::nodes;

pub(super) struct Routes {
    pub public: Router,
    pub loopback: Router,
    pub task: JoinHandle<()>,
    pub jobs: NodeJobs,
}

pub(super) async fn start(
    config: &Config,
    redactor: Arc<Redactor>,
    runtime: ComfyRuntime,
    mut stop: watch::Receiver<bool>,
    events: broadcast::Sender<Arc<WsEvent>>,
) -> Result<Routes, String> {
    let nodes_config = NodesConfig::from_config(config);
    let tools = Arc::new(ProcessNodeTools::new(&nodes_config, Arc::clone(&redactor)));
    let gate = Arc::new(ComfyMaintenance::new(runtime));
    let installed = InstalledNodes::new(tools.clone(), gate.clone());
    let jobs = NodeJobs::open(nodes_config, tools, gate, redactor)
        .await
        .map_err(|error| format!("cannot open the custom node jobs: {error}"))?;

    let (public, loopback) = nodes::routes(jobs.clone());
    let public = public.merge(nodes::installed_routes(installed));
    let worker = jobs.clone();
    let mut node_events = jobs.subscribe();
    let task = tokio::spawn(async move {
        tokio::select! {
            biased;
            _ = stop.wait_for(|stopped| *stopped) => {}
            () = relay(&mut node_events, &events) => {}
        }
        worker.shutdown().await;
    });
    Ok(Routes {
        public,
        loopback,
        task,
        jobs,
    })
}

async fn relay(
    receiver: &mut broadcast::Receiver<NodeEvent>,
    events: &broadcast::Sender<Arc<WsEvent>>,
) {
    loop {
        let event = match receiver.recv().await {
            Ok(event) => nodes::event(event),
            Err(broadcast::error::RecvError::Lagged(_)) => WsEvent::Resync(Resync {
                reason: ResyncReason::Overflow,
            }),
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let _ = events.send(Arc::new(event));
    }
}
