use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::{accept_async_with_config, tungstenite::protocol::WebSocketConfig};

const MAX_CLIENTS: usize = 8;
const MAX_PENDING_COMMANDS: usize = 128;
const MAX_COMMAND_BYTES: usize = 1024;

pub struct CompanionRemoteService {
    session: Mutex<Option<RemoteSession>>,
    listener_lifetime: Arc<tokio::sync::Mutex<()>>,
}

struct RemoteSession {
    commands: Arc<Mutex<VecDeque<String>>>,
    task: JoinHandle<()>,
    stopped: bool,
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        // Aborting the listener also drops its JoinSet and cancels every client,
        // including clients still waiting to finish the WebSocket handshake.
        self.task.abort();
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
            listener_lifetime: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn start(&self, port: u16) -> Result<(), tokio::runtime::TryCurrentError> {
        let mut session = self.session.lock().unwrap();
        if session
            .as_ref()
            .is_some_and(|s| !s.stopped && !s.task.is_finished())
        {
            return Ok(());
        }
        let runtime = tokio::runtime::Handle::try_current()?;
        session.take();
        let commands = Arc::new(Mutex::new(VecDeque::new()));
        let queue = commands.clone();
        let listener_lifetime = self.listener_lifetime.clone();
        let task = runtime.spawn(async move {
            // Every generation holds the same lease until its listener drops.
            // This also covers repeated stop/start calls that cancel an
            // intermediate generation before it ever starts running.
            let _lease = listener_lifetime.lock().await;
            if let Ok(listener) = TcpListener::bind(("0.0.0.0", port)).await {
                serve(listener, queue).await;
            }
        });
        *session = Some(RemoteSession {
            commands,
            task,
            stopped: false,
        });
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(session) = self.session.lock().unwrap().as_mut() {
            session.stopped = true;
            session.task.abort();
            session.commands.lock().unwrap().clear();
        }
    }

    pub fn drain_commands(&self) -> Vec<String> {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| !s.stopped)
            .map(|s| s.commands.lock().unwrap().drain(..).collect())
            .unwrap_or_default()
    }
}

impl Drop for CompanionRemoteService {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn serve(listener: TcpListener, commands: Arc<Mutex<VecDeque<String>>>) {
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { break };
                if clients.len() >= MAX_CLIENTS {
                    // Closing an excess connection keeps work bounded even if
                    // existing clients stop sending data or completing handshakes.
                    continue;
                }
                let queue = commands.clone();
                clients.spawn(async move {
                    let config = WebSocketConfig::default()
                        .max_message_size(Some(16 * 1024))
                        .max_frame_size(Some(16 * 1024));
                    let Ok(Ok(mut ws)) = tokio::time::timeout(
                        Duration::from_secs(5), accept_async_with_config(stream, Some(config)),
                    ).await else { return };
                    let hello = json!({ "type": "hello", "client": "Cinlum", "version": env!("CARGO_PKG_VERSION") });
                    if ws.send(tokio_tungstenite::tungstenite::Message::Text(hello.to_string().into())).await.is_err() {
                        return;
                    }
                    while let Some(Ok(msg)) = ws.next().await {
                        if let Ok(text) = msg.to_text()
                            && let Ok(v) = serde_json::from_str::<Value>(text)
                            && let Some(command) = v["command"].as_str()
                        {
                            queue_command(&mut queue.lock().unwrap(), command);
                        }
                    }
                });
            }
            _ = clients.join_next(), if !clients.is_empty() => {}
        }
    }
}

fn queue_command(queue: &mut VecDeque<String>, command: &str) {
    if command.len() > MAX_COMMAND_BYTES {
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

    #[test]
    fn starting_without_a_runtime_returns_an_error_without_a_session() {
        let service = CompanionRemoteService::new();
        assert!(service.start(0).is_err());
        assert!(service.session.lock().unwrap().is_none());
    }

    async fn start_fixture() -> (CompanionRemoteService, std::net::SocketAddr) {
        // Match production's bind address; clients still connect over loopback.
        let listener = TcpListener::bind(("0.0.0.0", 0)).await.unwrap();
        let addr =
            std::net::SocketAddr::from(([127, 0, 0, 1], listener.local_addr().unwrap().port()));
        let service = CompanionRemoteService::new();
        let commands = Arc::new(Mutex::new(VecDeque::new()));
        let queue = commands.clone();
        let listener_lifetime = service.listener_lifetime.clone();
        let task = tokio::spawn(async move {
            let _lease = listener_lifetime.lock().await;
            serve(listener, queue).await;
        });
        *service.session.lock().unwrap() = Some(RemoteSession {
            commands,
            task,
            stopped: false,
        });
        (service, addr)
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
        let (service, addr) = start_fixture().await;
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
            .await
            .unwrap();
        assert!(client.next().await.unwrap().unwrap().is_text());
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
    fn command_backlog_keeps_only_bounded_recent_input() {
        let mut queue = VecDeque::new();
        for i in 0..MAX_PENDING_COMMANDS * 4 {
            queue_command(&mut queue, &i.to_string());
        }
        assert_eq!(queue.len(), MAX_PENDING_COMMANDS);
        assert_eq!(
            queue.front().unwrap(),
            &(MAX_PENDING_COMMANDS * 3).to_string()
        );
        queue_command(&mut queue, &"x".repeat(MAX_COMMAND_BYTES + 1));
        assert_eq!(queue.len(), MAX_PENDING_COMMANDS);
    }
}
