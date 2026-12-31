//! WebSocket tunnel server: handshake, streams and DNS frames.

use crate::auth;
use crate::relay;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use perde_core::PROTOCOL_VERSION;
use perde_core::crypto::SessionCipher;
use perde_core::frame::{Frame, FrameKind, parse_open_payload};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// Upstream DNS default used when the environment does not name one.
pub const DEFAULT_DNS_UPSTREAM: &str = "1.1.1.1:53";

/// Frames kept per stream for a target that reads slower than the client sends
/// (at most 4 MiB). A stream that falls further behind is closed.
const STREAM_BUFFER_FRAMES: usize = 128;

/// Environment variable that allows private targets (tests only).
pub const ALLOW_PRIVATE_ENV: &str = "PERDE_ALLOW_PRIVATE_TARGETS";

/// Relay configuration.
#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub token: String,
    pub allowed_ports: Vec<u16>,
    pub dns_upstream: SocketAddr,
    pub allow_private_targets: bool,
    pub dns_timeout: Duration,
}

impl RelayConfig {
    /// Read the configuration from the environment.
    pub fn from_env() -> Result<Self, String> {
        let token_path = std::env::var("PERDE_TOKEN_FILE")
            .map_err(|_| "PERDE_TOKEN_FILE is required".to_owned())?;
        let content = std::fs::read_to_string(&token_path)
            .map_err(|err| format!("cannot read PERDE_TOKEN_FILE: {err}"))?;
        let token = content.lines().next().unwrap_or_default().trim().to_owned();
        if token.is_empty() {
            return Err("PERDE_TOKEN_FILE is empty".to_owned());
        }
        let ports_raw =
            std::env::var("PERDE_ALLOWED_PORTS").unwrap_or_else(|_| "80,443,53".to_owned());
        let mut allowed_ports = Vec::new();
        for part in ports_raw.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let port = trimmed
                .parse::<u16>()
                .map_err(|_| format!("invalid port in PERDE_ALLOWED_PORTS: {trimmed}"))?;
            allowed_ports.push(port);
        }
        if allowed_ports.is_empty() {
            return Err("PERDE_ALLOWED_PORTS names no port".to_owned());
        }
        let upstream_raw =
            std::env::var("PERDE_DNS_UPSTREAM").unwrap_or_else(|_| DEFAULT_DNS_UPSTREAM.to_owned());
        let dns_upstream = upstream_raw
            .parse::<SocketAddr>()
            .map_err(|_| format!("invalid PERDE_DNS_UPSTREAM: {upstream_raw}"))?;
        let allow_private_targets = std::env::var(ALLOW_PRIVATE_ENV)
            .is_ok_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
        Ok(Self {
            token,
            allowed_ports,
            dns_upstream,
            allow_private_targets,
            dns_timeout: Duration::from_secs(5),
        })
    }
}

/// Shared application state.
#[derive(Clone)]
pub struct AppState {
    config: Arc<RelayConfig>,
    version: Arc<str>,
}

impl AppState {
    /// Build state from configuration.
    #[must_use]
    pub fn new(config: RelayConfig) -> Self {
        Self {
            config: Arc::new(config),
            version: Arc::from(env!("CARGO_PKG_VERSION")),
        }
    }
}

/// Build the HTTP router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/tunnel", get(tunnel))
        .with_state(state)
}

async fn healthz(State(state): State<AppState>) -> impl IntoResponse {
    let body = serde_json::json!({
        "ok": true,
        "version": state.version.as_ref(),
        "protocol": PROTOCOL_VERSION,
    });
    (StatusCode::OK, body.to_string())
}

async fn tunnel(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

/// Plaintext frame used only during the handshake (Challenge, Auth, AuthOk, AuthFail).
async fn send_raw(
    socket: &mut WebSocket,
    kind: FrameKind,
    stream_id: u32,
    payload: Vec<u8>,
) -> bool {
    let Ok(bytes) = (Frame::new(kind, stream_id, payload)).encode() else {
        return false;
    };
    socket
        .send(Message::Binary(Bytes::from(bytes)))
        .await
        .is_ok()
}

async fn recv_raw(socket: &mut WebSocket) -> Option<Result<Frame, ()>> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Binary(bytes))) => {
                return Some(Frame::decode(&bytes).map_err(|_| ()));
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Text(_))) => {}
            Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
        }
    }
}

/// Sealed frame for everything after the handshake: the payload is encrypted
/// end to end between client and relay, invisible to Cloudflare and the path.
async fn send_sealed(
    socket: &mut WebSocket,
    cipher: &mut SessionCipher,
    kind: FrameKind,
    stream_id: u32,
    payload: Vec<u8>,
) -> bool {
    let Ok(bytes) = cipher.seal(&Frame::new(kind, stream_id, payload)) else {
        return false;
    };
    socket
        .send(Message::Binary(Bytes::from(bytes)))
        .await
        .is_ok()
}

async fn recv_sealed(
    socket: &mut WebSocket,
    cipher: &mut SessionCipher,
) -> Option<Result<Frame, ()>> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Binary(bytes))) => {
                return Some(cipher.open(&bytes).map_err(|_| ()));
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Text(_))) => {}
            Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
        }
    }
}

async fn handle_socket(mut socket: WebSocket, state: AppState) {
    let nonce = auth::new_nonce();
    if !send_raw(&mut socket, FrameKind::Challenge, 0, nonce.to_vec()).await {
        return;
    }
    // An unauthenticated peer must answer within 10 seconds or the socket is closed.
    let auth_result = tokio::time::timeout(Duration::from_secs(10), recv_raw(&mut socket)).await;
    let ok = match auth_result {
        Ok(Some(Ok(frame))) => {
            frame.kind == FrameKind::Auth
                && frame.stream_id == 0
                && auth::verify(&state.config.token, &nonce, &frame.payload)
        }
        _ => false,
    };
    if !ok {
        send_raw(&mut socket, FrameKind::AuthFail, 0, Vec::new()).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    if !send_raw(&mut socket, FrameKind::AuthOk, 0, Vec::new()).await {
        return;
    }
    let mut cipher = SessionCipher::server(&state.config.token, &nonce);

    // Only this loop writes the WebSocket. An outstanding dial reserves its id
    // but never blocks unrelated streams. Dropping the set cancels every worker.
    let (out, mut replies) = mpsc::channel::<Frame>(128);
    let mut streams = HashMap::<u32, Option<mpsc::Sender<Vec<u8>>>>::new();
    let mut workers = tokio::task::JoinSet::new();
    let dns_slots = Arc::new(tokio::sync::Semaphore::new(32));
    loop {
        tokio::select! {
            result = workers.join_next(), if !workers.is_empty() => {
                if result.is_some_and(|r| r.is_err()) { break; }
            }
            incoming = recv_sealed(&mut socket, &mut cipher) => {
                let Some(Ok(frame)) = incoming else { break };
                let id = frame.stream_id;
                match frame.kind {
                    FrameKind::Open => {
                        let error = if id == 0 {
                            Some("stream id 0")
                        } else if streams.contains_key(&id) {
                            Some("duplicate stream")
                        } else if streams.len() >= 512 {
                            Some("too many streams")
                        } else {
                            None
                        };
                        if let Some(msg) = error {
                            if !send_sealed(&mut socket, &mut cipher, FrameKind::OpenError, id, msg.as_bytes().to_vec()).await {
                                break;
                            }
                            continue;
                        }
                        let (tx, rx) = mpsc::channel(STREAM_BUFFER_FRAMES);
                        streams.insert(id, Some(tx));
                        workers.spawn(run_stream(frame, state.clone(), rx, out.clone()));
                    }
                    FrameKind::Data => {
                        if let Some(slot) = streams.get_mut(&id)
                            && slot.as_ref().is_some_and(|tx| tx.try_send(frame.payload).is_err())
                        {
                            // Reserve the id until the worker acknowledges termination.
                            *slot = None;
                        }
                    }
                    FrameKind::Close => {
                        if let Some(slot) = streams.get_mut(&id) {
                            *slot = None;
                        }
                    }
                    FrameKind::DnsQuery => {
                        let Ok(slot) = Arc::clone(&dns_slots).try_acquire_owned() else {
                            if !send_sealed(&mut socket, &mut cipher, FrameKind::DnsResponse, id, vec![]).await {
                                break;
                            }
                            continue;
                        };
                        let upstream = state.config.dns_upstream;
                        let timeout = state.config.dns_timeout;
                        let tx = out.clone();
                        workers.spawn(async move {
                            let _slot = slot;
                            let reply = relay::resolve_dns(&frame.payload, upstream, timeout)
                                .await.unwrap_or_default();
                            let _ = tx.send(Frame::new(FrameKind::DnsResponse, id, reply)).await;
                        });
                    }
                    FrameKind::Pad => {}
                    _ => break,
                }
            }
            Some(reply) = replies.recv() => {
                let id = reply.stream_id;
                if matches!(reply.kind, FrameKind::OpenError | FrameKind::Close) {
                    streams.remove(&id);
                }
                if !send_sealed(&mut socket, &mut cipher, reply.kind, id, reply.payload).await { break; }
            }
        }
    }
}

async fn connect_target(payload: &[u8], config: &RelayConfig) -> Result<TcpStream, &'static str> {
    let (host, port) = parse_open_payload(payload).map_err(|_| "bad open payload")?;
    if !config.allowed_ports.contains(&port) {
        return Err("port not allowed");
    }
    let target = if port == 53 {
        // TCP fallback must reach the same configured resolver as UDP, even
        // when the original query was addressed to the local router.
        config.dns_upstream
    } else {
        let ips = relay::resolve_target(&host, port)
            .await
            .map_err(|_| "resolve failed")?;
        let ip = ips
            .into_iter()
            .find(|ip| config.allow_private_targets || !relay::is_blocked_ip(*ip))
            .ok_or("address not allowed")?;
        SocketAddr::new(ip, port)
    };
    TcpStream::connect(target)
        .await
        .map_err(|_| "connect failed")
}

async fn run_stream(
    open: Frame,
    state: AppState,
    mut input: mpsc::Receiver<Vec<u8>>,
    out: mpsc::Sender<Frame>,
) {
    let id = open.stream_id;
    let dial = tokio::time::timeout(
        Duration::from_secs(10),
        connect_target(&open.payload, &state.config),
    );
    let result = tokio::select! {
        result=dial=>result.unwrap_or(Err("connect failed")),
        _=input.recv()=>{let _=out.send(Frame::new(FrameKind::Close,id,vec![])).await;return;}
    };
    let stream = match result {
        Ok(stream) => stream,
        Err(reason) => {
            let _ = out
                .send(Frame::new(
                    FrameKind::OpenError,
                    id,
                    reason.as_bytes().to_vec(),
                ))
                .await;
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    if out
        .send(Frame::new(FrameKind::OpenOk, id, vec![]))
        .await
        .is_err()
    {
        return;
    }
    let (mut reader, mut writer) = stream.into_split();
    let receive = async {
        let mut buf = vec![0; 32768];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0
                || out
                    .send(Frame::new(FrameKind::Data, id, buf[..n].to_vec()))
                    .await
                    .is_err()
            {
                break;
            }
        }
    };
    let send = async {
        while let Some(data) = input.recv().await {
            if !matches!(
                tokio::time::timeout(Duration::from_secs(30), writer.write_all(&data)).await,
                Ok(Ok(()))
            ) {
                return;
            }
        }
        let _ = writer.shutdown().await;
    };
    tokio::pin!(receive);
    tokio::select! {
        ()=&mut receive=>{},
        ()=send=>{let _=tokio::time::timeout(Duration::from_secs(5),receive).await;}
    }
    let _ = out.send(Frame::new(FrameKind::Close, id, vec![])).await;
}
