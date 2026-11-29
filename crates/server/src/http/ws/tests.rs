use std::{
    fs::{self, OpenOptions},
    io::Write,
    net::SocketAddr,
    sync::atomic::{AtomicUsize, Ordering},
};

use axum::{Router, routing::get};
use contracts::v1::{LogsResponse, RuntimeState};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::sleep,
};

use super::{super::logs, *};

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn reconnect_uses_a_fresh_session_cursor_and_catches_up_without_duplicate_lines() {
    timeout(TEST_TIMEOUT, async {
        let fixture = Fixture::start().await;
        fixture.wait_for_log_cursor(2).await;
        let mut first = Socket::connect(fixture.addr).await;
        let hello = first.event().await;
        let WsFrame {
            seq: 1,
            event: WsEvent::Hello(hello),
        } = hello
        else {
            panic!("expected hello first: {hello:?}");
        };
        assert_eq!(hello.log_next_seq, 2);
        assert_eq!(hello.runtime.state, RuntimeState::Stopped);
        let epoch = hello.log_epoch.expect("the hello identifies the log epoch");
        assert_eq!(fixture.clients.load(Ordering::SeqCst), 1);

        fixture.append("live\n");
        let live = first.event().await;
        assert!(
            matches!(live, WsFrame { seq: 2, event: WsEvent::LogLines(lines) }
            if lines.lines.len() == 1 && lines.lines[0].seq == 2)
        );
        drop(first);

        fixture.append("offline\n");
        fixture.wait_for_log_cursor(4).await;
        let mut second = Socket::connect(fixture.addr).await;
        let hello = second.event().await;
        assert!(
            matches!(hello, WsFrame { seq: 1, event: WsEvent::Hello(hello) }
            if hello.log_next_seq == 4 && hello.log_epoch.as_deref() == Some(epoch.as_str()))
        );

        fixture.append("overlap\n");
        let event = second.event().await;
        let WsFrame {
            seq: 2,
            event: WsEvent::LogLines(batch),
        } = event
        else {
            panic!("expected the first live batch after hello: {event:?}");
        };
        assert_eq!(batch.lines[0].seq, 4);

        let page = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{}/api/v1/logs?after_seq=2", fixture.addr))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<LogsResponse>()
            .await
            .unwrap();
        assert_eq!((page.first_seq, page.next_seq), (1, 5));
        let catch_up: Vec<_> = page
            .lines
            .iter()
            .map(|line| (line.seq, line.text.as_str()))
            .collect();
        assert_eq!(catch_up, [(3, "offline"), (4, "overlap")]);
        assert_eq!(page.lines.last(), batch.lines.first());

        fixture.stop.send(true).unwrap();
        let (opcode, payload) = second.message().await;
        assert_eq!(opcode, 8);
        assert_eq!(&payload[..2], &close_code::AWAY.to_be_bytes());
        fixture.hub.wait_for_sessions().await;
        assert_eq!(fixture.clients.load(Ordering::SeqCst), 0);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn overflow_clears_the_old_queue_and_preserves_session_sequence() {
    timeout(TEST_TIMEOUT, async {
        let fixture = Fixture::start().await;
        fixture.wait_for_log_cursor(2).await;
        let mut socket = Socket::connect(fixture.addr).await;
        assert!(matches!(socket.event().await.event, WsEvent::Hello(_)));

        for _ in 0..=QUEUE_CAPACITY {
            fixture.hub.publish(WsEvent::RuntimeStatus(stopped()));
        }
        assert_eq!(
            socket.event().await,
            WsFrame {
                seq: 2,
                event: WsEvent::Resync(Resync {
                    reason: ResyncReason::Overflow
                })
            }
        );
        fixture.hub.publish(WsEvent::RuntimeStatus(stopped()));
        assert_eq!(
            socket.event().await,
            WsFrame {
                seq: 3,
                event: WsEvent::RuntimeStatus(stopped())
            }
        );
    })
    .await
    .unwrap();
}

struct Fixture {
    addr: SocketAddr,
    hub: WsHub,
    log: Arc<ProgramLog>,
    clients: Arc<AtomicUsize>,
    stop: watch::Sender<bool>,
    tail_task: JoinHandle<()>,
    server_task: JoinHandle<()>,
    dir: tempfile::TempDir,
}

impl Fixture {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("comfy.log");
        fs::write(&path, b"startup\n").unwrap();
        let log = Arc::new(ProgramLog::new(path, Arc::default()));
        let (stop, stop_rx) = watch::channel(false);
        let (sender, _) = broadcast::channel(QUEUE_CAPACITY);
        let clients = Arc::new(AtomicUsize::new(0));
        let hub = WsHub::new(
            "test",
            false,
            Arc::clone(&log),
            stopped,
            stop_rx.clone(),
            sender,
        )
        .with_client_guard({
            let clients = Arc::clone(&clients);
            move || {
                clients.fetch_add(1, Ordering::SeqCst);
                Client(Arc::clone(&clients))
            }
        });
        let tail_task = tokio::spawn({
            let log = Arc::clone(&log);
            let hub = hub.clone();
            async move {
                log.run(stop_rx, move |lines| hub.publish_log_lines(lines))
                    .await
            }
        });
        let router = Router::new()
            .route("/api/v1/ws", get(upgrade))
            .with_state(hub.clone())
            .merge(
                Router::new()
                    .route("/api/v1/logs", get(logs::snapshot))
                    .with_state(Arc::clone(&log)),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            addr,
            hub,
            log,
            clients,
            stop,
            tail_task,
            server_task,
            dir,
        }
    }

    fn append(&self, text: &str) {
        OpenOptions::new()
            .append(true)
            .open(self.dir.path().join("comfy.log"))
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    async fn wait_for_log_cursor(&self, seq: u64) {
        while self.log.next_seq() < seq {
            sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        self.tail_task.abort();
        self.server_task.abort();
    }
}

struct Client(Arc<AtomicUsize>);

impl Drop for Client {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn stopped() -> RuntimeStatus {
    RuntimeStatus {
        state: RuntimeState::Stopped,
        since_ms: 0,
        pid: None,
        last_exit: None,
        last_lines: None,
    }
}

struct Socket(BufReader<TcpStream>);

impl Socket {
    async fn connect(addr: SocketAddr) -> Self {
        let mut stream = BufReader::new(TcpStream::connect(addr).await.unwrap());
        let request = format!(
            "GET /api/v1/ws HTTP/1.1\r\nHost: {addr}\r\n\
            Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
            Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        stream
            .get_mut()
            .write_all(request.as_bytes())
            .await
            .unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("HTTP/1.1 101 "), "{line}");
        while line != "\r\n" {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        }
        Self(stream)
    }

    async fn event(&mut self) -> WsFrame {
        let (opcode, payload) = self.message().await;
        assert_eq!(opcode, 1);
        serde_json::from_slice(&payload).unwrap()
    }

    async fn message(&mut self) -> (u8, Vec<u8>) {
        let flags = self.0.read_u8().await.unwrap();
        assert_eq!(flags & 0xf0, 0x80);
        let length = self.0.read_u8().await.unwrap();
        assert_eq!(length & 0x80, 0);
        let length = match length {
            126 => self.0.read_u16().await.unwrap().into(),
            127 => self.0.read_u64().await.unwrap(),
            length => length.into(),
        };
        assert!(length < 1024 * 1024);
        let mut payload = vec![0; length as usize];
        self.0.read_exact(&mut payload).await.unwrap();
        (flags & 0x0f, payload)
    }
}
