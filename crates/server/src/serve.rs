//! `vjump-manager serve`: the composition root. It reads the configuration, installs
//! logging, binds the public and loopback listeners and serves both until SIGTERM or Ctrl-C.
//!
//! Shutdown (FR-BE-CFG-6) stops accepting requests and lets in-flight ones finish. It never
//! touches ComfyUI: `start.sh` decides about that (FR-START-9).

mod acquisition;
mod composition;
mod nodes;

use std::{
    net::{Ipv4Addr, SocketAddr},
    process::ExitCode,
    sync::Arc,
};

use infrastructure::{
    config::{Config, ConfigError},
    fs::metadata_contained,
    logging,
    shared::redact::Redactor,
};
use tokio::{net::TcpListener, sync::watch};

use crate::build_info;

/// Exit code for an invalid configuration.
const EXIT_CONFIG: u8 = 2;
/// Exit code for a runtime failure (logging, bind, serve).
const EXIT_FAILURE: u8 = 1;

/// Runs the manager until it is told to stop.
pub async fn run() -> ExitCode {
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{}", describe_config_error(&error));
            return ExitCode::from(EXIT_CONFIG);
        }
    };
    let redactor = Arc::new(Redactor::default());
    for secret in config.secrets() {
        redactor.register_secret(secret.expose());
    }
    #[cfg(unix)]
    let _instance_lock = match infrastructure::manager_lock::ManagerLock::try_acquire(
        std::path::Path::new("/tmp/vjump-manager.lock"),
    ) {
        Ok(lock) => lock,
        Err(error) => {
            let message = format!("cannot acquire the manager instance lock: {error}");
            eprintln!("error: {}", redactor.redact(&message));
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    let subscriber = match logging::build(&config.log_path, config.log_level, Arc::clone(&redactor))
    {
        Ok(subscriber) => subscriber,
        Err(error) => {
            eprintln!("error: {}", redactor.redact(&error.to_string()));
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        eprintln!("error: a logging subscriber is already installed");
        return ExitCode::from(EXIT_FAILURE);
    }
    match serve(config, Arc::clone(&redactor)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            tracing::error!("{message}");
            eprintln!("error: {}", redactor.redact(&message));
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

/// The message printed for a bad configuration: one line per bad key.
fn describe_config_error(error: &ConfigError) -> String {
    let mut message = String::from("error: invalid configuration");
    for problem in &error.problems {
        message.push_str(&format!("\n  {}: {}", problem.key, problem.reason));
    }
    message
}

async fn serve(config: Config, redactor: Arc<Redactor>) -> Result<(), String> {
    let build = build_info();
    tracing::info!(version = %build.version, commit = %build.commit, "starting vjump-manager");
    match metadata_contained(&config.web_dist, &config.web_dist).await {
        Ok(meta) if meta.is_dir() => {}
        _ => tracing::warn!(
            web_dist = %config.web_dist.display(),
            "WEB_DIST is not a readable directory: the web UI will answer 404"
        ),
    }

    let public_address = SocketAddr::new(config.host, config.port);
    let loopback_address =
        SocketAddr::new(Ipv4Addr::LOCALHOST.into(), config.manager_internal_port);
    let public_listener = bind("public", public_address).await?;
    let loopback_listener = bind("loopback", loopback_address).await?;

    let (stop_sender, stop_receiver) = watch::channel(false);
    let routes = composition::build(config, build, redactor, stop_receiver.clone()).await?;
    tokio::spawn(async move {
        shutdown_signal().await;
        tracing::info!("shutdown signal received: no longer accepting requests");
        let _ = stop_sender.send(true);
    });

    let public_server = axum::serve(
        public_listener,
        routes
            .public
            .into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stopped(stop_receiver.clone()));
    let loopback_server = axum::serve(loopback_listener, routes.loopback)
        .with_graceful_shutdown(stopped(stop_receiver));
    let (public_result, loopback_result) = tokio::join!(public_server, loopback_server);
    routes.hub.wait_for_sessions().await;
    routes
        .acquisition_task
        .await
        .map_err(|error| format!("download task failed: {error}"))??;
    routes
        .nodes_task
        .await
        .map_err(|error| format!("custom node task failed: {error}"))?;
    routes
        .log_task
        .await
        .map_err(|error| format!("log task failed: {error}"))?;
    public_result.map_err(|error| format!("public listener failed: {error}"))?;
    loopback_result.map_err(|error| format!("loopback listener failed: {error}"))?;
    tracing::info!("stopped");
    Ok(())
}

async fn bind(name: &str, address: SocketAddr) -> Result<TcpListener, String> {
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("cannot bind the {name} listener on {address}: {error}"))?;
    tracing::info!(%address, "{name} listener ready");
    Ok(listener)
}

async fn stopped(mut receiver: watch::Receiver<bool>) {
    let _ = receiver.wait_for(|stop| *stop).await;
}

/// Resolves on SIGTERM (unix) or Ctrl-C.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut sigterm) => {
                sigterm.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use infrastructure::config::Config;

    use super::*;

    #[test]
    fn every_bad_key_is_listed_on_its_own_line() {
        let error = Config::from_vars([("PORT", "x"), ("HOST", "y")]).unwrap_err();
        let message = describe_config_error(&error);
        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(lines[0], "error: invalid configuration");
        assert_eq!(lines.len(), 3, "{message}");
        assert!(lines[1].trim_start().starts_with("HOST: "));
        assert!(lines[2].trim_start().starts_with("PORT: "));
    }

    #[tokio::test]
    async fn binding_an_address_in_use_names_the_listener_and_address() {
        let taken = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = taken.local_addr().unwrap();
        let error = bind("public", address).await.unwrap_err();
        assert!(
            error.starts_with("cannot bind the public listener on 127.0.0.1:"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn the_stop_watch_resolves_when_set() {
        let (sender, receiver) = watch::channel(false);
        let waiter = tokio::spawn(stopped(receiver));
        sender.send(true).unwrap();
        waiter.await.unwrap();
    }
}
