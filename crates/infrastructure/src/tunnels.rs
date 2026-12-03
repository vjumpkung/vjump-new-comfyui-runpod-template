//! Startup and supervision of Cloudflare quick tunnels (FR-BE-TUN-1).

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::Command,
    sync::watch,
    time::{self, Instant},
};

use crate::system::{LinkKind, Service, ServiceLink};

const LISTENER_POLL: Duration = Duration::from_secs(1);
const FIRST_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(300);
const STDERR_TAIL_LINES: usize = 20;
const STDERR_LINE_BYTES: usize = 512;
const STDERR_DRAIN: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelState {
    Starting,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelUpdate {
    pub port: u16,
    pub state: TunnelState,
    pub url: Option<String>,
}

/// Cached tunnel state. The default instance has no tunnel workers.
#[derive(Clone, Default)]
pub struct Tunnels {
    state: Arc<Mutex<BTreeMap<u16, TunnelUpdate>>>,
}

impl Tunnels {
    /// Starts one worker per configured port when enabled. A worker waits for
    /// its local service before launching cloudflared and stops on shutdown.
    pub fn start(
        enabled: bool,
        ports: impl IntoIterator<Item = u16>,
        shutdown: watch::Receiver<bool>,
        on_update: impl Fn(TunnelUpdate) + Send + Sync + 'static,
    ) -> Self {
        let tunnels = Self::default();
        if enabled {
            let on_update = Arc::new(on_update);
            let ports: BTreeSet<_> = ports.into_iter().filter(|&port| port != 0).collect();
            for port in ports {
                let tunnels = tunnels.clone();
                let mut shutdown = shutdown.clone();
                let on_update = Arc::clone(&on_update);
                tokio::spawn(async move {
                    let publish = |state, url| tunnels.publish(port, state, url, &*on_update);
                    tokio::select! {
                        biased;
                        _ = shutdown.wait_for(|stopped| *stopped) => {}
                        _ = supervise(
                            || wait_for_listener(port),
                            || run_cloudflared(port, &publish),
                            &publish,
                        ) => {}
                    }
                    tunnels.retire(port, &*on_update);
                });
            }
        }
        tunnels
    }

    /// Returns only live quick tunnel links. Retried ports replace their old URL.
    pub fn active_links(&self) -> Vec<ServiceLink> {
        self.state
            .lock()
            .expect("tunnel state lock")
            .values()
            .filter_map(|update| {
                let url = update.url.clone()?;
                Some(ServiceLink {
                    service: Service::Tunnel,
                    label: format!("Cloudflare tunnel ({})", update.port),
                    port: update.port,
                    url: Some(url),
                    kind: LinkKind::Absolute,
                })
            })
            .collect()
    }

    fn publish(
        &self,
        port: u16,
        state: TunnelState,
        url: Option<String>,
        on_update: &impl Fn(TunnelUpdate),
    ) {
        let update = TunnelUpdate { port, state, url };
        self.state
            .lock()
            .expect("tunnel state lock")
            .insert(port, update.clone());
        on_update(update);
    }

    fn retire(&self, port: u16, on_update: &impl Fn(TunnelUpdate)) {
        let previous = self.state.lock().expect("tunnel state lock").remove(&port);
        if previous.is_some_and(|update| update.state != TunnelState::Down) {
            on_update(TunnelUpdate {
                port,
                state: TunnelState::Down,
                url: None,
            });
        }
    }
}

async fn wait_for_listener(port: u16) {
    let addresses = [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
    ];
    loop {
        if time::timeout(LISTENER_POLL, TcpStream::connect(&addresses[..]))
            .await
            .is_ok_and(|result| result.is_ok())
        {
            return;
        }
        time::sleep(LISTENER_POLL).await;
    }
}

async fn supervise<Ready, Run>(
    mut wait_for_listener: impl FnMut() -> Ready,
    mut run: impl FnMut() -> Run,
    publish: &impl Fn(TunnelState, Option<String>),
) where
    Ready: Future<Output = ()>,
    Run: Future<Output = Option<Instant>>,
{
    let mut retry = FIRST_RETRY;
    loop {
        wait_for_listener().await;
        publish(TunnelState::Starting, None);
        let up_since = run().await;
        publish(TunnelState::Down, None);
        if up_since.is_some_and(|since| since.elapsed() >= MAX_RETRY) {
            retry = FIRST_RETRY;
        }
        time::sleep(retry).await;
        retry = (retry * 2).min(MAX_RETRY);
    }
}

async fn run_cloudflared(
    port: u16,
    publish: &impl Fn(TunnelState, Option<String>),
) -> Option<Instant> {
    let mut child = match Command::new("cloudflared")
        .args(["tunnel", "--url", &format!("http://localhost:{port}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!(port, error_kind = ?error.kind(), "could not start cloudflared");
            return None;
        }
    };

    let stderr = child.stderr.take().expect("cloudflared stderr is piped");
    let mut lines = BufReader::new(stderr).split(b'\n');
    let mut up_since = None;
    let mut tail = VecDeque::new();
    loop {
        tokio::select! {
            status = child.wait() => {
                let _ = time::timeout(STDERR_DRAIN, async {
                    while let Ok(Some(line)) = lines.next_segment().await {
                        push_tail(&mut tail, &line);
                    }
                })
                .await;
                log_exit(port, status, &tail);
                break;
            }
            line = lines.next_segment() => match line {
                Ok(Some(line)) => {
                    push_tail(&mut tail, &line);
                    if up_since.is_none() && let Some(url) = parse_url(&line) {
                        tracing::info!("PORT : {port} - {url}");
                        publish(TunnelState::Up, Some(url.to_owned()));
                        up_since = Some(Instant::now());
                    }
                }
                Ok(None) => {
                    log_exit(port, child.wait().await, &tail);
                    break;
                }
                Err(error) => {
                    tracing::warn!(port, error_kind = ?error.kind(), "could not read cloudflared stderr");
                    let _ = child.kill().await;
                    break;
                }
            },
        }
    }
    up_since
}

fn log_exit(port: u16, status: io::Result<std::process::ExitStatus>, stderr: &VecDeque<String>) {
    match status {
        Ok(status) => tracing::warn!(port, %status, ?stderr, "cloudflared exited"),
        Err(error) => {
            tracing::warn!(port, error_kind = ?error.kind(), ?stderr, "could not wait for cloudflared")
        }
    }
}

fn push_tail(tail: &mut VecDeque<String>, line: &[u8]) {
    let line = line.trim_ascii();
    if line.is_empty() {
        return;
    }
    if tail.len() == STDERR_TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(
        String::from_utf8_lossy(&line[..line.len().min(STDERR_LINE_BYTES)]).into_owned(),
    );
}

fn parse_url(line: &[u8]) -> Option<&str> {
    std::str::from_utf8(line)
        .ok()?
        .split(|c: char| {
            c.is_ascii_whitespace()
                || matches!(c, '|' | '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>')
        })
        .find_map(|token| {
            let url = token.strip_suffix('/').unwrap_or(token);
            let label = url
                .strip_prefix("https://")?
                .strip_suffix(".trycloudflare.com")?;
            (label.len() <= 63
                && label.starts_with(|c: char| c.is_ascii_alphanumeric())
                && label.ends_with(|c: char| c.is_ascii_alphanumeric())
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
            .then_some(url)
        })
}

#[cfg(test)]
mod tests {
    use std::future;

    use tokio::sync::{Notify, mpsc};

    use super::*;

    const URL: &str = "https://fixture-quick.trycloudflare.com";

    #[test]
    fn disabled_tunnels_require_no_runtime_and_have_no_links() {
        let (_stop, shutdown) = watch::channel(false);
        let tunnels = Tunnels::start(false, [8000, 8188], shutdown, |_| {
            panic!("disabled tunnels must not publish updates");
        });
        assert!(tunnels.active_links().is_empty());
    }

    #[test]
    fn extracts_the_trycloudflare_host_from_stderr() {
        assert_eq!(
            parse_url(b"2026-01-01T00:00:00Z INF | https://fixture-quick.trycloudflare.com |"),
            Some(URL),
        );
        assert_eq!(
            parse_url(br#"{"message":"| https://fixture-quick.trycloudflare.com/ |"}"#),
            Some(URL),
        );
        for line in [
            "Requesting new quick Tunnel on trycloudflare.com...",
            "https://api.trycloudflare.com/tunnel",
            "https://fixture-quick.trycloudflare.com.example.test",
            "https://fixture-quick.trycloudflare.com@evil.test",
            "https://ftp:pw@fixture-quick.trycloudflare.com",
            "https://.trycloudflare.com",
            "https://-fixture.trycloudflare.com",
            "https://fixture.trycloudflare.com:441",
            "http://fixture-quick.trycloudflare.com",
        ] {
            assert_eq!(parse_url(line.as_bytes()), None, "{line}");
        }
    }

    #[test]
    fn keeps_a_bounded_stderr_tail() {
        let mut tail = VecDeque::new();
        push_tail(&mut tail, b" \t\r");
        push_tail(&mut tail, b"");
        assert!(tail.is_empty());

        push_tail(&mut tail, b"ERR failed\r");
        assert_eq!(tail[0], "ERR failed");

        push_tail(&mut tail, &[b'a'; 600]);
        assert_eq!(tail[1].len(), STDERR_LINE_BYTES);

        push_tail(&mut tail, b"bad \xff");
        assert!(tail[2].contains('\u{FFFD}'));

        for index in 0..STDERR_TAIL_LINES {
            push_tail(&mut tail, format!("line {index}").as_bytes());
        }
        assert_eq!(tail.len(), STDERR_TAIL_LINES);
        assert_eq!(tail.front().map(String::as_str), Some("line 0"));
        assert!(tail.iter().all(|line| line != "ERR failed"));
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_readiness_and_clears_link_before_retry() {
        let tunnels = Tunnels::default();
        let ready = Arc::new(Notify::new());
        let exited = Arc::new(Notify::new());
        let (updates, mut observer) = mpsc::unbounded_channel();
        let worker = tokio::spawn({
            let tunnels = tunnels.clone();
            let ready = Arc::clone(&ready);
            let exited = Arc::clone(&exited);
            async move {
                let publish = |state, url| {
                    tunnels.publish(8000, state, url, &|event| updates.send(event).unwrap());
                };
                supervise(
                    || ready.notified(),
                    || async {
                        let up_since = Instant::now();
                        publish(TunnelState::Up, Some(URL.to_owned()));
                        exited.notified().await;
                        Some(up_since)
                    },
                    &publish,
                )
                .await;
            }
        });
        time::advance(MAX_RETRY).await;
        assert!(observer.try_recv().is_err());

        ready.notify_one();
        assert_eq!(observer.recv().await.unwrap().state, TunnelState::Starting);
        assert_eq!(observer.recv().await.unwrap().state, TunnelState::Up);
        assert_eq!(tunnels.active_links()[0].url.as_deref(), Some(URL));

        exited.notify_one();
        let event = observer.recv().await.unwrap();
        assert_eq!(event.state, TunnelState::Down);
        assert!(event.url.is_none());
        assert!(tunnels.active_links().is_empty());

        ready.notify_one();
        time::advance(FIRST_RETRY - Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(observer.try_recv().is_err());
        time::advance(Duration::from_secs(1)).await;
        assert_eq!(observer.recv().await.unwrap().state, TunnelState::Starting);
        worker.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn increases_backoff_for_repeated_failures_and_caps_it_at_five_minutes() {
        let (starts, mut observer) = mpsc::unbounded_channel();
        let worker = tokio::spawn(async move {
            supervise(|| future::ready(()), || future::ready(None), &|state, _| {
                if state == TunnelState::Starting {
                    starts.send(Instant::now()).unwrap();
                }
            })
            .await;
        });
        let mut previous = observer.recv().await.unwrap();
        for seconds in [5, 10, 20, 40, 80, 160, 300, 300] {
            let next = observer.recv().await.unwrap();
            assert_eq!(next - previous, Duration::from_secs(seconds));
            previous = next;
        }
        worker.abort();
    }
}
