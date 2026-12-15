use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_tungstenite::{
    accept_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

const MAX_CONTROLLERS: usize = 8;
const MAX_PAIRINGS: usize = 10;
const MAX_PAIRINGS_PER_ADDRESS: usize = 2;
const MAX_PENDING_COMMANDS: usize = 128;

pub struct CompanionRemoteService {
    session: Mutex<Option<RemoteSession>>,
}

struct RemoteSession {
    commands: Arc<Mutex<VecDeque<String>>>,
    port: u16,
    loopback: bool,
    code: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Default for CompanionRemoteService {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanionRemoteService {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
        }
    }

    pub fn start(&self, port: u16) -> std::io::Result<String> {
        self.start_listener(port, false).map(|(_, code)| code)
    }

    pub(crate) fn start_ephemeral(&self) -> std::io::Result<(u16, String)> {
        self.start_listener(0, true)
    }

    fn start_listener(&self, port: u16, loopback: bool) -> std::io::Result<(u16, String)> {
        let mut session = self.session.lock().unwrap();
        if let Some(active) = &*session
            && active.port == port
            && active.loopback == loopback
            && active
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
        {
            return Ok((active.port, active.code.clone()));
        }
        session.take();
        let commands = Arc::new(Mutex::new(VecDeque::new()));
        let queue = commands.clone();
        let code = format!("{:012}", rand::random_range(0..1_000_000_000_000u64));
        let pairing = code.clone();
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let (started, ready) = std::sync::mpsc::sync_channel(1);
        // UI callers may have no Tokio context. Own the runtime and join its
        // thread on retirement so a successful restart never races an old bind.
        let worker = std::thread::Builder::new()
            .name("cinlum-remote".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = started.send(Err(error));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let address = if loopback {
                        std::net::Ipv4Addr::LOCALHOST
                    } else {
                        std::net::Ipv4Addr::UNSPECIFIED
                    };
                    let listener = match TcpListener::bind((address, port)).await {
                        Ok(listener) => listener,
                        Err(error) => {
                            let _ = started.send(Err(error));
                            return;
                        }
                    };
                    if started
                        .send(listener.local_addr().map(|addr| addr.port()))
                        .is_err()
                    {
                        return;
                    }
                    tokio::select! {
                        _ = shutdown => {},
                        _ = serve(listener, queue, pairing) => {},
                    }
                });
            })?;
        let port = ready
            .recv()
            .map_err(|_| std::io::Error::other("Remote listener exited during startup"))??;
        *session = Some(RemoteSession {
            commands,
            port,
            loopback,
            code: code.clone(),
            stop: Some(stop),
            worker: Some(worker),
        });
        Ok((port, code))
    }

    pub fn stop(&self) {
        self.session.lock().unwrap().take();
    }

    pub fn drain_commands(&self) -> Vec<String> {
        self.try_drain_commands().unwrap_or_default()
    }

    pub(crate) fn try_drain_commands(&self) -> std::io::Result<Vec<String>> {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| {
                s.worker
                    .as_ref()
                    .is_some_and(|worker| !worker.is_finished())
            })
            .map(|s| s.commands.lock().unwrap().drain(..).collect())
            .ok_or_else(|| std::io::Error::other("Companion Remote listener is not running"))
    }
}

impl Drop for CompanionRemoteService {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn serve(listener: TcpListener, commands: Arc<Mutex<VecDeque<String>>>, code: String) {
    serve_with_accept(|| listener.accept(), commands, code).await;
}

// Once admitted, a pairing keeps its place through completion or timeout.
// Two devices can pair concurrently behind one address. Give one more a
// turn as soon as either finishes, without starting its handshake timer yet.
struct PendingPairings<T> {
    active: VecDeque<(IpAddr, T)>,
    next: HashMap<IpAddr, T>,
}

impl<T> PendingPairings<T> {
    fn new() -> Self {
        Self {
            active: VecDeque::new(),
            next: HashMap::new(),
        }
    }

    fn has_capacity(&self) -> bool {
        self.active.len() + self.next.len() < MAX_PAIRINGS
    }

    fn admit(&mut self, address: IpAddr, attempt: T) {
        if !self.has_capacity() {
            return;
        }
        let count = self.active.iter().filter(|(ip, _)| *ip == address).count();
        if count < MAX_PAIRINGS_PER_ADDRESS {
            self.active.push_back((address, attempt));
        } else {
            self.next.entry(address).or_insert(attempt);
        }
    }

    fn finish(&mut self, index: usize) {
        let (address, _) = self.active.remove(index).expect("completed pairing");
        if let Some(attempt) = self.next.remove(&address) {
            self.active.push_back((address, attempt));
        }
    }
}

type Controller = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

async fn pair_controller(stream: tokio::net::TcpStream, code: &str) -> Option<Controller> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(16 * 1024))
        .max_frame_size(Some(16 * 1024));
    let mut ws = tokio::time::timeout(
        Duration::from_secs(5),
        accept_async_with_config(stream, Some(config)),
    )
    .await
    .ok()?
    .ok()?;
    let hello =
        json!({ "type": "hello", "client": "Cinlum", "version": env!("CARGO_PKG_VERSION") });
    let pair = tokio::time::timeout(Duration::from_secs(30), async {
        ws.send(Message::Text(hello.to_string().into()))
            .await
            .ok()?;
        loop {
            match ws.next().await?.ok()? {
                Message::Ping(_) | Message::Pong(_) => continue,
                Message::Text(text) => return Some(text),
                _ => return None,
            }
        }
    })
    .await
    .ok()??;
    if serde_json::from_str::<Value>(&pair)
        .ok()
        .is_none_or(|v| v["pair"].as_str() != Some(code))
    {
        return None;
    }
    Some(ws)
}

async fn serve_with_accept<F>(
    mut accept: impl FnMut() -> F,
    commands: Arc<Mutex<VecDeque<String>>>,
    code: String,
) where
    F: std::future::Future<Output = std::io::Result<(tokio::net::TcpStream, std::net::SocketAddr)>>,
{
    let mut clients = JoinSet::new();
    let mut waiting = PendingPairings::new();
    loop {
        tokio::select! {
            biased;
            _ = clients.join_next(), if !clients.is_empty() => {}
            (paired, index) = async {
                let (paired, index, _) = futures_util::future::select_all(
                    waiting.active.iter_mut().map(|(_, attempt)| attempt)
                ).await;
                (paired, index)
            }, if !waiting.active.is_empty() => {
                waiting.finish(index);
                let Some(mut ws): Option<Controller> = paired else { continue };
                if clients.len() >= MAX_CONTROLLERS { continue; }
                let queue = commands.clone();
                clients.spawn(async move {
                    while let Some(Ok(msg)) = ws.next().await {
                        if msg.is_text() && let Ok(text) = msg.to_text()
                            && let Ok(v) = serde_json::from_str::<Value>(text)
                            && let Some(command) = v["command"].as_str()
                        {
                            queue_command(&mut queue.lock().unwrap(), command);
                        }
                    }
                });
            }
            // Leave further arrivals in the TCP backlog while all places
            // are occupied. Completed pairings are polled before admissions.
            accepted = async { accept().await }, if waiting.has_capacity() => {
                let Ok((stream, address)) = accepted else {
                    // The outer shutdown select cancels this delay as well as accept.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                if clients.len() < MAX_CONTROLLERS {
                    waiting.admit(address.ip(), Box::pin(pair_controller(stream, &code)));
                }
            }
        }
    }
}

fn queue_command(queue: &mut VecDeque<String>, command: &str) {
    if !matches!(
        command,
        "play" | "pause" | "toggle" | "seek_forward" | "seek_backward"
    ) {
        return;
    }
    // Playback commands are transient. Prefer recent input when the UI has
    // stopped polling instead of retaining an unbounded history of stale input.
    if queue.len() == MAX_PENDING_COMMANDS {
        queue.pop_front();
    }
    queue.push_back(command.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn temporary_accept_error_backs_off_and_retries_until_cancelled() {
        let retried = tokio::sync::Notify::new();
        let mut initial: Option<tokio::time::Instant> = None;
        let accept = || {
            if let Some(start) = initial {
                assert!(start.elapsed() >= Duration::from_millis(90));
                retried.notify_one();
            } else {
                initial = Some(tokio::time::Instant::now());
            }
            std::future::ready(Err(std::io::Error::other("temporary accept failure")))
        };
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let mut serving = Box::pin(serve_with_accept(accept, queue.clone(), String::new()));
        tokio::select! {
            _ = &mut serving => panic!("a failed accept stopped the worker"),
            _ = retried.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(2)) => panic!("accept was not retried"),
        }
        drop(serving);
        assert_eq!(Arc::strong_count(&queue), 1);
    }

    #[test]
    fn ephemeral_session_reports_bound_port_and_retirement() {
        let service = CompanionRemoteService::new();
        let (port, code) = service.start_ephemeral().unwrap();
        assert_ne!(port, 0);
        assert_eq!(code.len(), 12);
        assert!(service.try_drain_commands().unwrap().is_empty());
        service.stop();
        assert!(service.try_drain_commands().is_err());
    }

    #[test]
    fn starts_without_ambient_runtime_and_reports_bind_failure() {
        let service = CompanionRemoteService::new();
        let busy = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        assert!(service.start(port).is_err());
        assert!(service.session.lock().unwrap().is_none());
        drop(busy);
        let code = service.start(port).unwrap();
        assert_eq!(service.start(port).unwrap(), code);
        service.stop();
        assert_ne!(service.start(port).unwrap(), code);
    }

    async fn start_fixture() -> (CompanionRemoteService, std::net::SocketAddr) {
        let service = CompanionRemoteService::new();
        service.start(0).unwrap();
        let port = service.session.lock().unwrap().as_ref().unwrap().port;
        (service, ([127, 0, 0, 1], port).into())
    }

    #[tokio::test]
    async fn paired_client_delivers_playback_commands() {
        paired_fixture([]).await;
    }

    #[tokio::test]
    async fn paired_client_delivers_playback_commands_after_control_frames() {
        paired_fixture([Message::Ping(Default::default())]).await;
        paired_fixture([Message::Pong(Default::default())]).await;
    }

    async fn paired_fixture(
        frames: impl IntoIterator<Item = Message>,
    ) -> (
        CompanionRemoteService,
        std::net::SocketAddr,
        tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
    ) {
        let service = CompanionRemoteService::new();
        let (port, code) = service.start_ephemeral().unwrap();
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        client.next().await.unwrap().unwrap();
        for frame in frames {
            client.send(frame).await.unwrap();
        }
        for msg in [json!({"pair":code}), json!({"command":"play"})] {
            client
                .send(Message::Text(msg.to_string().into()))
                .await
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let batch = service.drain_commands();
                if !batch.is_empty() {
                    assert_eq!(batch, ["play"]);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        (service, addr, client)
    }

    async fn wait_for_hello(addr: std::net::SocketAddr) {
        loop {
            // A connection accepted just before shutdown can stall in either
            // the WebSocket handshake or hello. Bound each attempt so it cannot
            // consume the caller's entire restart deadline and prevent retries.
            let attempt = async {
                let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
                    .await
                    .ok()?;
                client.next().await?.ok()
            };
            if let Ok(Some(message)) =
                tokio::time::timeout(Duration::from_millis(100), attempt).await
                && message.is_text()
            {
                let hello: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                assert_eq!(hello["type"], "hello");
                assert_eq!(hello["client"], "Cinlum");
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn stop_releases_idle_listener_and_connected_clients() {
        // The helper waits until a paired controller has delivered a command.
        let (service, addr, mut client) = paired_fixture([]).await;
        service.stop();
        let result = tokio::time::timeout(Duration::from_secs(1), client.next())
            .await
            .unwrap();
        assert!(result.is_none() || result.is_some_and(|r| r.is_err()));
        let listener = TcpListener::bind(addr).await.unwrap();
        drop(listener);
        assert!(service.drain_commands().is_empty());
    }

    #[tokio::test]
    async fn immediate_restart_waits_for_previous_listener_to_release_port() {
        let (service, addr) = start_fixture().await;
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        client.next().await.unwrap().unwrap();
        for _ in 0..10 {
            service.stop();
            service.start(addr.port()).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(1), wait_for_hello(addr))
            .await
            .expect("the final remote generation must accept a new client within one second");
    }

    #[tokio::test]
    async fn readiness_probe_retries_when_a_retired_connection_stalls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // A TCP connection can be established against a retiring listener
            // without its WebSocket handshake ever completing. Keep that socket
            // alive while a subsequent connection reaches the ready generation.
            let (_retired, _) = listener.accept().await.unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            let mut client = accept_async_with_config(stream, None).await.unwrap();
            let hello = json!({ "type": "hello", "client": "Cinlum" });
            client
                .send(tokio_tungstenite::tungstenite::Message::Text(
                    hello.to_string().into(),
                ))
                .await
                .unwrap();
        });
        tokio::time::timeout(Duration::from_secs(1), wait_for_hello(addr))
            .await
            .expect("a stale handshake must not prevent a subsequent readiness probe");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn dropping_service_cancels_incomplete_handshakes_and_releases_queue() {
        let (service, addr) = start_fixture().await;
        let mut client = TcpStream::connect(addr).await.unwrap();
        let queue = Arc::downgrade(&service.session.lock().unwrap().as_ref().unwrap().commands);
        tokio::task::yield_now().await;
        drop(service);
        use tokio::io::AsyncReadExt;
        let mut byte = [0];
        let closed = tokio::time::timeout(Duration::from_secs(1), client.read(&mut byte))
            .await
            .unwrap();
        assert!(
            matches!(closed, Ok(0))
                || closed.is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset)
        );
        assert!(queue.upgrade().is_none());
    }

    #[test]
    fn shared_address_pairings_keep_their_turn_and_progress_in_order() {
        let first = IpAddr::from([192, 0, 2, 1]);
        let second = IpAddr::from([192, 0, 2, 2]);
        let mut waiting = PendingPairings::new();
        for index in 0..100 {
            waiting.admit(first, index);
        }
        waiting.admit(second, 100);
        assert_eq!(waiting.active, [(first, 0), (first, 1), (second, 100)]);
        assert_eq!(waiting.next.get(&first), Some(&2));
        waiting.finish(1);
        assert_eq!(waiting.active, [(first, 0), (second, 100), (first, 2)]);
        assert!(waiting.next.is_empty());
        waiting.admit(first, 101);
        waiting.finish(1);
        assert_eq!(waiting.next.get(&first), Some(&101));
        waiting.finish(0);
        assert_eq!(waiting.active, [(first, 2), (first, 101)]);
        assert!(waiting.next.is_empty());
    }

    #[test]
    fn full_pairing_pool_applies_backpressure_without_evicting_any_attempt() {
        let mut waiting = PendingPairings::new();
        let address = |id| IpAddr::from([192, 0, 2, id as u8]);
        for id in 0..MAX_PAIRINGS {
            assert!(waiting.has_capacity());
            waiting.admit(address(id), id);
        }
        for id in MAX_PAIRINGS..100 {
            assert!(!waiting.has_capacity());
            waiting.admit(address(id), id);
        }
        assert!(waiting.active.iter().map(|(_, id)| *id).eq(0..MAX_PAIRINGS));
        // Once the first attempt completes, the next arrival also receives
        // a full turn, even if the remaining original attempts are still open.
        waiting.finish(0);
        assert!(waiting.has_capacity());
        waiting.admit(address(100), 100);
        for id in 101..150 {
            waiting.admit(address(id), id);
        }
        assert_eq!(waiting.active.back(), Some(&(address(100), 100)));
        assert!(!waiting.has_capacity());
    }

    #[test]
    fn deferred_pairings_share_the_same_bounded_budget() {
        let mut waiting = PendingPairings::new();
        for index in 0..MAX_PAIRINGS {
            waiting.admit(IpAddr::from([192, 0, 2, (index / 3) as u8]), index);
        }
        assert_eq!(waiting.next.len(), 3);
        assert!(!waiting.has_capacity());
        for _ in 0..MAX_PAIRINGS {
            waiting.finish(0);
            assert!(waiting.has_capacity());
        }
        assert!(waiting.active.is_empty() && waiting.next.is_empty());
    }

    #[test]
    fn command_backlog_keeps_only_bounded_recent_input() {
        let mut queue = VecDeque::new();
        queue_command(&mut queue, "unsupported");
        assert!(queue.is_empty());
        queue_command(&mut queue, "play");
        for _ in 0..MAX_PENDING_COMMANDS {
            queue_command(&mut queue, "pause");
        }
        assert_eq!(queue.len(), MAX_PENDING_COMMANDS);
        assert_eq!(queue.front().unwrap(), "pause");
    }
}
