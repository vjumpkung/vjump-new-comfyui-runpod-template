//! Compose PH3 adapters and relay queue events to the v1 WebSocket hub.

use std::sync::Arc;

use axum::Router;
use contracts::v1::{DownloadRemoved, Resync, ResyncReason, WsEvent};
use infrastructure::{
    catalog::Catalog,
    categories::CategoryMap,
    config::{Config, Secret},
    credentials::Credentials,
    download_engines::ManagedDownloader,
    download_queue::{DownloadQueue, QueueConfig, QueueEvent},
    model_sources::ModelSources,
    shared::redact::Redactor,
};
use tokio::{
    sync::{broadcast, watch},
    task::JoinHandle,
};

use crate::http::{
    downloads::{self, present},
    files, model_catalog, settings,
};

pub(super) struct Routes {
    pub public: Router,
    pub loopback: Router,
    pub task: JoinHandle<Result<(), String>>,
    pub queue: DownloadQueue,
}

pub(super) async fn start(
    config: &Config,
    redactor: Arc<Redactor>,
    mut stop: watch::Receiver<bool>,
    events: broadcast::Sender<Arc<WsEvent>>,
    auth_enabled: bool,
) -> Result<Routes, String> {
    let config_downloads = &config.downloads;
    let credentials = Arc::new(Credentials::new(
        secret(config.civitai_token.as_ref()),
        secret(
            config
                .hf_token
                .as_ref()
                .or(config.huggingface_token.as_ref()),
        ),
        Arc::clone(&redactor),
    ));
    let resolver = Arc::new(
        ModelSources::new(Arc::clone(&credentials), Arc::clone(&redactor))
            .map_err(|error| format!("cannot initialize the model sources: {error}"))?,
    );
    let catalog = Arc::new(Catalog::new(
        &config_downloads.catalog_url,
        config_downloads.catalog_ttl,
        &config_downloads.state_dir,
        Arc::clone(&redactor),
    ));
    let categories = Arc::new(CategoryMap::new(
        &config.runtime.comfy_path,
        &config_downloads.resource_path,
    ));
    let downloader = Arc::new(
        ManagedDownloader::start(config_downloads.concurrency, Arc::clone(&redactor))
            .map_err(|error| format!("cannot initialize the download engines: {error}"))?,
    );
    let queue = match DownloadQueue::open(
        QueueConfig {
            state_dir: config_downloads.state_dir.clone(),
            concurrency: config_downloads.concurrency,
            autoresume: config_downloads.autoresume,
        },
        resolver.clone(),
        Arc::clone(&categories) as Arc<_>,
        Arc::clone(&downloader) as Arc<_>,
        Arc::clone(&redactor),
    )
    .await
    {
        Ok(queue) => queue,
        Err(error) => {
            downloader.shutdown().await;
            return Err(format!("cannot open the download queue: {error}"));
        }
    };

    let (downloads, loopback) =
        downloads::routes(queue.clone(), Arc::clone(&catalog), Arc::clone(&redactor));
    let public = downloads
        .merge(settings::routes(
            credentials,
            resolver.clone(),
            downloader.clone(),
            auth_enabled,
        ))
        .merge(files::routes(
            config.output_path.clone(),
            config_downloads.state_dir.clone(),
            categories.clone(),
        ))
        .merge(model_catalog::routes(
            Arc::clone(&catalog),
            categories,
            resolver,
            redactor,
            events.clone(),
        ));
    let mut queue_events = queue.subscribe();
    let mut catalog_stop = stop.clone();
    let catalog_task = tokio::spawn(async move {
        tokio::select! {
            _ = catalog.get() => {}
            _ = catalog_stop.wait_for(|stopped| *stopped) => {}
        }
    });
    let worker = queue.clone();
    let task = tokio::spawn(async move {
        tokio::select! {
            biased;
            _ = stop.wait_for(|stopped| *stopped) => {}
            () = relay(&mut queue_events, &events) => {}
        }
        let result = worker
            .shutdown()
            .await
            .map_err(|error| format!("cannot close the download queue: {error}"));
        downloader.shutdown().await;
        catalog_task.abort();
        result
    });
    Ok(Routes {
        public,
        loopback,
        task,
        queue,
    })
}

fn secret(value: Option<&Secret>) -> Option<String> {
    value.map(|value| value.expose().to_owned())
}

async fn relay(
    receiver: &mut broadcast::Receiver<QueueEvent>,
    events: &broadcast::Sender<Arc<WsEvent>>,
) {
    loop {
        let event = match receiver.recv().await {
            Ok(QueueEvent::Updated(job)) => WsEvent::DownloadUpdated(present::job(job)),
            Ok(QueueEvent::Progress { id, progress }) => {
                WsEvent::DownloadProgress(present::progress(id, progress))
            }
            Ok(QueueEvent::Removed(id)) => {
                WsEvent::DownloadRemoved(DownloadRemoved { id: id.to_string() })
            }
            Ok(QueueEvent::TokenRequired { job, reason }) => {
                let Some(event) = present::token_required(job, reason) else {
                    continue;
                };
                WsEvent::TokenRequired(event)
            }
            Err(broadcast::error::RecvError::Lagged(_)) => WsEvent::Resync(Resync {
                reason: ResyncReason::Overflow,
            }),
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let _ = events.send(Arc::new(event));
    }
}
