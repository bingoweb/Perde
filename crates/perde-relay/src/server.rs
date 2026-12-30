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
use perde_core::frame::{Frame, FrameKind, parse_open_payload};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// Upstream DNS default used when the environment does not name one.
pub const DEFAULT_DNS_UPSTREAM: &str = "1.1.1.1:53";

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

async fn send_frame(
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

async fn recv_frames(socket: &mut WebSocket) -> Option<Result<Frame, ()>> {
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

type Streams = Arc<Mutex<HashMap<u32, mpsc::UnboundedSender<Vec<u8>>>>>;

async fn handle_socket(mut socket: WebSocket, state: AppState) {
    let nonce = auth::new_nonce();
    if !send_frame(&mut socket, FrameKind::Challenge, 0, nonce.to_vec()).await {
        return;
    }
    // An unauthenticated peer must answer within 10 seconds or the socket is closed.
    let auth_result = tokio::time::timeout(Duration::from_secs(10), recv_frames(&mut socket)).await;
    let ok = match auth_result {
        Ok(Some(Ok(frame))) => {
            frame.kind == FrameKind::Auth
                && frame.stream_id == 0
                && auth::verify(&state.config.token, &nonce, &frame.payload)
        }
        _ => false,
    };
    if !ok {
        send_frame(&mut socket, FrameKind::AuthFail, 0, Vec::new()).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    if !send_frame(&mut socket, FrameKind::AuthOk, 0, Vec::new()).await {
        return;
    }

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let streams: Streams = Arc::new(Mutex::new(HashMap::new()));

    loop {
        tokio::select! {
            incoming = recv_frames(&mut socket) => {
                let Some(Ok(frame)) = incoming else {
                    break;
                };
                match frame.kind {
                    FrameKind::Open => {
                        if !handle_open(&frame, &mut socket, &state, &streams, &out_tx).await {
                            break;
                        }
                    }
                    FrameKind::Data => {
                        if let Some(sender) = streams.lock().expect("streams lock").get(&frame.stream_id).cloned()
                            && sender.send(frame.payload).is_err()
                        {
                            streams.lock().expect("streams lock").remove(&frame.stream_id);
                        }
                    }
                    FrameKind::Close => {
                        streams.lock().expect("streams lock").remove(&frame.stream_id);
                    }
                    FrameKind::DnsQuery => {
                        let out = out_tx.clone();
                        let upstream = state.config.dns_upstream;
                        let dns_timeout = state.config.dns_timeout;
                        let stream_id = frame.stream_id;
                        tokio::spawn(async move {
                            let answer = relay::resolve_dns(&frame.payload, upstream, dns_timeout)
                                .await
                                .unwrap_or_default();
                            send_encoded(&out, FrameKind::DnsResponse, stream_id, answer);
                        });
                    }
                    FrameKind::Pad => {}
                    _ => break,
                }
            }
            outbound = out_rx.recv() => {
                match outbound {
                    Some(bytes) => {
                        if socket.send(Message::Binary(Bytes::from(bytes))).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
    }
    streams.lock().expect("streams lock").clear();
}

fn send_encoded(
    out: &mpsc::UnboundedSender<Vec<u8>>,
    kind: FrameKind,
    stream_id: u32,
    payload: Vec<u8>,
) {
    if let Ok(bytes) = (Frame::new(kind, stream_id, payload)).encode() {
        let _ = out.send(bytes);
    }
}

async fn handle_open(
    frame: &Frame,
    socket: &mut WebSocket,
    state: &AppState,
    streams: &Streams,
    out_tx: &mpsc::UnboundedSender<Vec<u8>>,
) -> bool {
    let stream_id = frame.stream_id;
    if streams.lock().expect("streams lock").len() >= 512 {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"too many streams".to_vec(),
        )
        .await;
    }
    if stream_id == 0 {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"stream id 0".to_vec(),
        )
        .await;
    }
    if streams
        .lock()
        .expect("streams lock")
        .contains_key(&stream_id)
    {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"duplicate stream".to_vec(),
        )
        .await;
    }
    let Ok((host, port)) = parse_open_payload(&frame.payload) else {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"bad open payload".to_vec(),
        )
        .await;
    };
    if !state.config.allowed_ports.contains(&port) {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"port not allowed".to_vec(),
        )
        .await;
    }
    let Ok(ips) = relay::resolve_target(&host, port).await else {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"resolve failed".to_vec(),
        )
        .await;
    };
    let target = if state.config.allow_private_targets {
        ips.first().copied()
    } else {
        ips.iter().copied().find(|ip| !relay::is_blocked_ip(*ip))
    };
    let Some(ip) = target else {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"address not allowed".to_vec(),
        )
        .await;
    };
    let connect = tokio::time::timeout(
        Duration::from_secs(10),
        TcpStream::connect(SocketAddr::new(ip, port)),
    )
    .await;
    let Ok(Ok(stream)) = connect else {
        return send_frame(
            socket,
            FrameKind::OpenError,
            stream_id,
            b"connect failed".to_vec(),
        )
        .await;
    };
    let _ = stream.set_nodelay(true);
    let (mut read_half, mut write_half) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    streams.lock().expect("streams lock").insert(stream_id, tx);
    if !send_frame(socket, FrameKind::OpenOk, stream_id, Vec::new()).await {
        return false;
    }
    tokio::spawn(async move {
        while let Some(chunk) = rx.recv().await {
            if write_half.write_all(&chunk).await.is_err() {
                break;
            }
        }
        let _ = write_half.shutdown().await;
    });
    let out = out_tx.clone();
    let streams_for_reader = Arc::clone(streams);
    tokio::spawn(async move {
        let mut buf = vec![0u8; 32_768];
        loop {
            match read_half.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(read) => send_encoded(&out, FrameKind::Data, stream_id, buf[..read].to_vec()),
            }
        }
        send_encoded(&out, FrameKind::Close, stream_id, Vec::new());
        streams_for_reader
            .lock()
            .expect("streams lock")
            .remove(&stream_id);
    });
    true
}
