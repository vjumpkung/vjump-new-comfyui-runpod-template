//! Session transport for typed v1 events (FR-BE-WS-1 through FR-BE-WS-4).

#[cfg(all(test, unix))]
mod tests;

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code, rejection::WebSocketUpgradeRejection},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};
use contracts::v1::{Hello, LogLines, Resync, ResyncReason, RuntimeStatus, WsEvent, WsFrame};
use futures_util::SinkExt;
use infrastructure::program_log::{ProgramLog, ProgramLogLine};
use tokio::{
    sync::{RwLock, broadcast, watch},
    time::{Instant, MissedTickBehavior, interval_at, timeout},
};

use super::{error_response, logs::present_line};

/// Number of pending events each session can fall behind by.
pub const QUEUE_CAPACITY: usize = 1_024;
const PING_INTERVAL: Duration = Duration::from_secs(25);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Nonblocking publisher and shared session configuration.
#[derive(Clone)]
pub struct WsHub {
    hub: Arc<Hub>,
    client_guard: Option<Arc<ClientGuard>>,
}

type ClientGuard = dyn Fn() -> Box<dyn Send> + Send + Sync;

struct Hub {
    events: broadcast::Sender<Arc<WsEvent>>,
    server_version: String,
    auth_enabled: bool,
    log: Arc<ProgramLog>,
    log_epoch: String,
    runtime_status: Box<dyn Fn() -> RuntimeStatus + Send + Sync>,
    stop: watch::Receiver<bool>,
    sessions: Arc<RwLock<()>>,
}

impl WsHub {
    pub fn new(
        server_version: impl Into<String>,
        auth_enabled: bool,
        log: Arc<ProgramLog>,
        runtime_status: impl Fn() -> RuntimeStatus + Send + Sync + 'static,
        stop: watch::Receiver<bool>,
        events: broadcast::Sender<Arc<WsEvent>>,
    ) -> Self {
        let started_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            hub: Arc::new(Hub {
                events,
                server_version: server_version.into(),
                auth_enabled,
                log,
                log_epoch: format!("{started_ns}-{}", std::process::id()),
                runtime_status: Box::new(runtime_status),
                stop,
                sessions: Arc::new(RwLock::new(())),
            }),
            client_guard: None,
        }
    }

    /// Keeps an observer's client registration alive for each upgraded session.
    pub fn with_client_guard<G>(mut self, connect: impl Fn() -> G + Send + Sync + 'static) -> Self
    where
        G: Send + 'static,
    {
        self.client_guard = Some(Arc::new(move || Box::new(connect())));
        self
    }

    /// Publishes a state change without waiting for any socket to send it.
    pub fn publish(&self, event: WsEvent) {
        let _ = self.hub.events.send(Arc::new(event));
    }

    /// Connects the log adapter's batched notification to the realtime hub.
    pub fn publish_log_lines(&self, lines: Vec<ProgramLogLine>) {
        if !lines.is_empty() {
            self.publish(WsEvent::LogLines(LogLines {
                lines: lines.into_iter().map(present_line).collect(),
            }));
        }
    }

    /// Wait for upgraded sessions to finish after signaling shutdown.
    pub async fn wait_for_sessions(&self) {
        let _sessions = self.hub.sessions.write().await;
    }

    async fn run_session(&self, mut socket: WebSocket) {
        let mut stop = self.hub.stop.clone();
        // Subscribe before sampling hello or starting clients that may publish.
        let events = self.hub.events.subscribe();
        let _client_guard = self.client_guard.as_ref().map(|connect| connect());
        tokio::select! {
            biased;
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => {
                close(&mut socket, close_code::AWAY, "server shutdown").await;
            }
            () = self.send_events(&mut socket, events) => {}
        }
    }

    async fn send_events(
        &self,
        socket: &mut WebSocket,
        mut events: broadcast::Receiver<Arc<WsEvent>>,
    ) {
        let mut session_seq = 1;
        let hello = WsEvent::Hello(Hello {
            server_version: self.hub.server_version.clone(),
            auth_enabled: self.hub.auth_enabled,
            runtime: (self.hub.runtime_status)(),
            log_next_seq: self.hub.log.next_seq(),
            log_epoch: Some(self.hub.log_epoch.clone()),
        });
        if !send_frame(socket, &mut session_seq, hello).await {
            return;
        }

        let mut ping = interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
        ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_ping = 0u64;
        let mut awaiting_pong = false;
        let mut misses = 0;
        loop {
            tokio::select! {
                incoming = socket.recv() => match incoming {
                    Some(Ok(Message::Pong(bytes))) if bytes.as_ref() == last_ping.to_be_bytes() => {
                        awaiting_pong = false;
                        misses = 0;
                    }
                    Some(Ok(Message::Close(_))) => {
                        let _ = timeout(WRITE_TIMEOUT, socket.flush()).await;
                        return;
                    }
                    Some(Err(_)) | None => return,
                    _ => {}
                },
                _ = ping.tick() => {
                    misses += usize::from(awaiting_pong);
                    if misses == 2 {
                        close(socket, close_code::POLICY, "pong timeout").await;
                        return;
                    }
                    last_ping += 1;
                    awaiting_pong = true;
                    if !send_message(socket, Message::Ping(last_ping.to_be_bytes().to_vec().into())).await {
                        return;
                    }
                }
                event = events.recv() => {
                    let event = match event {
                        Ok(event) => event.as_ref().clone(),
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            events = events.resubscribe();
                            WsEvent::Resync(Resync { reason: ResyncReason::Overflow })
                        }
                        Err(broadcast::error::RecvError::Closed) => return,
                    };
                    if !send_frame(socket, &mut session_seq, event).await {
                        return;
                    }
                }
            }
        }
    }
}

pub(super) async fn upgrade(
    State(hub): State<WsHub>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(error) => {
            let status = error.into_response().status();
            return error_response(status, "bad_request", "WebSocket upgrade required.");
        }
    };
    let session = Arc::clone(&hub.hub.sessions).read_owned().await;
    if *hub.hub.stop.borrow() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "The server is shutting down.",
        );
    }
    upgrade
        .max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(move |socket| async move {
            let _session = session;
            hub.run_session(socket).await;
        })
}

async fn send_frame(socket: &mut WebSocket, seq: &mut u64, event: WsEvent) -> bool {
    let Ok(frame) = serde_json::to_string(&WsFrame { seq: *seq, event }) else {
        return false;
    };
    if !send_message(socket, Message::Text(frame.into())).await {
        return false;
    }
    *seq += 1;
    true
}

async fn send_message(socket: &mut WebSocket, message: Message) -> bool {
    matches!(
        timeout(WRITE_TIMEOUT, socket.send(message)).await,
        Ok(Ok(()))
    )
}

async fn close(socket: &mut WebSocket, code: u16, reason: &'static str) {
    send_message(
        socket,
        Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })),
    )
    .await;
}
