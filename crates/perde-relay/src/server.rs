//! WebSocket tunnel server: handshake, streams and DNS frames.

use crate::auth;
use crate::places::{DEFAULT_PATH, Places};
use crate::relay;
use crate::usage::{self, Usage};
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use futures_util::SinkExt;
use perde_core::crypto::SessionCipher;
use perde_core::exchange;
use perde_core::frame::{Frame, FrameKind, HEADER_LEN, parse_open_payload};
use perde_core::mould::{self, Mould, Word};
use perde_core::origin::Origin;
use perde_core::{
    FEATURES, HANDSHAKE_VERSION, MAX_PADDING, MAX_PAYLOAD, PROTOCOL_VERSION, USAGE_HOST, flow,
};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

/// Upstream DNS default used when the environment does not name one.
pub const DEFAULT_DNS_UPSTREAM: &str = "1.1.1.1:53";

/// Frames kept per stream for a target that reads slower than the client sends
/// (at most 4 MiB). A stream that falls further behind is closed.
const STREAM_BUFFER_FRAMES: usize = 128;

/// Largest message a client may send: one frame. Without a limit an unknown peer
/// could make the relay hold 64 MiB before it has proved anything.
const MAX_MESSAGE: usize = HEADER_LEN + MAX_PAYLOAD + MAX_PADDING;

/// Transfer frames waiting for the way to the client.
const BULK_QUEUE: usize = 4;

/// Environment variable that allows private targets (tests only).
pub const ALLOW_PRIVATE_ENV: &str = "PERDE_ALLOW_PRIVATE_TARGETS";

/// Relay configuration.
#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub token: String,
    pub allowed_ports: Vec<u16>,
    pub dns_upstream: SocketAddr,
    /// Asked only while nothing listens at `dns_upstream`.
    pub dns_fallback: Option<SocketAddr>,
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
        let dns_fallback = match std::env::var("PERDE_DNS_FALLBACK") {
            Ok(text) if !text.is_empty() => Some(
                text.parse::<SocketAddr>()
                    .map_err(|_| format!("invalid PERDE_DNS_FALLBACK: {text}"))?,
            ),
            _ => None,
        };
        let allow_private_targets = std::env::var(ALLOW_PRIVATE_ENV)
            .is_ok_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
        Ok(Self {
            token,
            allowed_ports,
            dns_upstream,
            dns_fallback,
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
    pub places: Arc<Places>,
    pub usage: Arc<Usage>,
}

impl AppState {
    /// Build state from configuration.
    #[must_use]
    pub fn new(config: RelayConfig) -> Self {
        let places = std::env::var_os("PERDE_PLACES").unwrap_or_else(|| DEFAULT_PATH.into());
        let usage = std::env::var_os("PERDE_USAGE").unwrap_or_else(|| usage::DEFAULT_PATH.into());
        let quota = std::env::var("PERDE_MONTHLY_QUOTA_GB")
            .ok()
            .and_then(|gigabytes| gigabytes.trim().parse().ok());
        Self {
            config: Arc::new(config),
            version: Arc::from(env!("CARGO_PKG_VERSION")),
            places: Arc::new(Places::new(places.into())),
            usage: Arc::new(Usage::new(usage.into(), quota)),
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
    ws.max_message_size(MAX_MESSAGE)
        .max_frame_size(MAX_MESSAGE)
        .on_upgrade(move |socket| handle_socket(socket, state))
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

/// Send frames in one go, so that the sizes of the single ones do not show.
async fn deliver(
    socket: &mut WebSocket,
    cipher: &mut SessionCipher,
    flow: &mut flow::Sender,
    frames: Vec<Frame>,
) -> bool {
    for frame in frames {
        let Ok(bytes) = cipher.seal(&frame) else {
            return false;
        };
        flow.sent(mould::flow_len(&frame), Instant::now());
        if socket
            .feed(Message::Binary(Bytes::from(bytes)))
            .await
            .is_err()
        {
            return false;
        }
    }
    socket.flush().await.is_ok()
}

/// What may leave of a frame now: all of it, or what the mould gives out for it.
fn pour(mould: &mut Option<Mould>, frame: Frame, urgent: bool) -> Vec<Frame> {
    match mould {
        Some(mould) => mould.offer(frame, urgent, Instant::now()),
        None => vec![frame],
    }
}

async fn send_report(socket: &mut WebSocket, cipher: &mut SessionCipher, total: u64) -> bool {
    let report = flow::report(total);
    send_sealed(
        socket,
        cipher,
        report.kind,
        report.stream_id,
        report.payload,
    )
    .await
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

/// Check a client's answer to the Challenge; gives back the session and the payload of
/// AuthOk. A client up to 0.1.12 answers with the proof alone, one up to 0.1.24 adds a
/// nonce of its own, a newer one offers one-time keys.
fn admit(token: &str, challenge: &[u8], answer: &[u8]) -> Option<(SessionCipher, Vec<u8>)> {
    if answer.len() == exchange::AUTH_LEN {
        let (cipher, share) = exchange::accept(token, challenge, answer)?;
        return Some((cipher, [&[FEATURES], share.as_slice()].concat()));
    }
    let (proof, own) = answer.split_at_checked(auth::NONCE_LEN)?;
    let salt = match own.len() {
        0 => challenge.to_vec(),
        auth::NONCE_LEN => [challenge, own].concat(),
        _ => return None,
    };
    auth::verify(token, &salt, proof).then(|| (SessionCipher::server(token, &salt), vec![FEATURES]))
}

async fn handle_socket(mut socket: WebSocket, state: AppState) {
    let mut challenge = auth::new_nonce().to_vec();
    challenge.push(HANDSHAKE_VERSION);
    if !send_raw(&mut socket, FrameKind::Challenge, 0, challenge.clone()).await {
        return;
    }
    // An unauthenticated peer must answer within 10 seconds or the socket is closed.
    let auth_result = tokio::time::timeout(Duration::from_secs(10), recv_raw(&mut socket)).await;
    let admitted = match auth_result {
        Ok(Some(Ok(frame))) if frame.kind == FrameKind::Auth && frame.stream_id == 0 => {
            admit(&state.config.token, &challenge, &frame.payload)
        }
        _ => None,
    };
    let Some((mut cipher, reply)) = admitted else {
        send_raw(&mut socket, FrameKind::AuthFail, 0, Vec::new()).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    };
    if !send_raw(&mut socket, FrameKind::AuthOk, 0, reply).await {
        return;
    }

    // Only this loop writes the WebSocket. An outstanding dial reserves its id
    // but never blocks unrelated streams. Dropping the set cancels every worker.
    let (urgent_tx, mut urgent) = mpsc::channel::<Frame>(256);
    // Kept short: whatever waits here delays the first bytes of every other stream.
    let (bulk_tx, mut bulk) = mpsc::channel::<Frame>(BULK_QUEUE);
    let out = Out {
        urgent: urgent_tx,
        bulk: bulk_tx,
    };
    let mut sender = flow::Sender::default();
    let mut receiver = flow::Receiver::default();
    let mut client_takes_reports = false;
    let mut streams = HashMap::<u32, Option<mpsc::Sender<Vec<u8>>>>::new();
    let mut workers = tokio::task::JoinSet::new();
    let dns_slots = Arc::new(tokio::sync::Semaphore::new(32));
    // Only for a client that has asked for it.
    let mut mould = None::<Mould>;
    loop {
        let tick = mould.as_ref().and_then(Mould::next_tick);
        let takes_bulk = match &mould {
            Some(mould) if mould.holds() => mould.has_room(),
            _ => sender.may_send(),
        };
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
                    FrameKind::Report => {
                        let Some(total) = flow::parse_report(&frame.payload) else { break };
                        sender.reported(total, Instant::now());
                        // Answer the first one, so the client limits itself from the start.
                        if !client_takes_reports
                            && !send_report(&mut socket, &mut cipher, receiver.total()).await
                        {
                            break;
                        }
                        client_takes_reports = true;
                    }
                    FrameKind::Data => {
                        if let Some(report) = receiver.arrived(frame.payload.len())
                            && client_takes_reports
                            && !send_report(&mut socket, &mut cipher, report).await
                        {
                            break;
                        }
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
                        let config = Arc::clone(&state.config);
                        let tx = out.urgent.clone();
                        workers.spawn(async move {
                            let _slot = slot;
                            let reply = relay::resolve_dns(&frame.payload, config.dns_upstream, config.dns_fallback, config.dns_timeout)
                                .await.unwrap_or_default();
                            let _ = tx.send(Frame::new(FrameKind::DnsResponse, id, reply)).await;
                        });
                    }
                    FrameKind::Pad => match mould::word(&frame) {
                        Some(Word::Switch(on)) => {
                            let mut frames: Vec<_> =
                                mould.take().into_iter().flat_map(Mould::empty).collect();
                            if on {
                                mould = Some(Mould::leading());
                                frames.push(mould::level(0));
                            }
                            if !deliver(&mut socket, &mut cipher, &mut sender, frames).await { break; }
                        }
                        Some(Word::Level(_)) => {}
                        None => {
                            if let Some(report) = receiver.arrived(mould::flow_len(&frame))
                                && client_takes_reports
                                && !send_report(&mut socket, &mut cipher, report).await
                            {
                                break;
                            }
                        }
                    },
                    _ => break,
                }
            }
            Some(reply) = urgent.recv() => {
                if reply.kind == FrameKind::OpenError {
                    streams.remove(&reply.stream_id);
                }
                let frames = pour(&mut mould, reply, true);
                if !deliver(&mut socket, &mut cipher, &mut sender, frames).await { break; }
            }
            () = tokio::time::sleep_until(tick.unwrap_or_else(Instant::now).into()), if tick.is_some() => {
                let Some(mould) = &mut mould else { continue };
                let frames = mould.tick(sender.may_send(), Instant::now());
                if !deliver(&mut socket, &mut cipher, &mut sender, frames).await { break; }
            }
            Some(reply) = bulk.recv(), if takes_bulk => {
                // OpenOk was queued before the stream's data and has to leave first.
                let mut frames = Vec::new();
                while let Ok(first) = urgent.try_recv() {
                    if first.kind == FrameKind::OpenError {
                        streams.remove(&first.stream_id);
                    }
                    frames.extend(pour(&mut mould, first, true));
                }
                if reply.kind == FrameKind::Close {
                    streams.remove(&reply.stream_id);
                }
                frames.extend(pour(&mut mould, reply, false));
                if !deliver(&mut socket, &mut cipher, &mut sender, frames).await { break; }
            }
        }
    }
}

/// The two ways to the client. Answers to DNS and Open overtake transfers.
#[derive(Clone)]
struct Out {
    urgent: mpsc::Sender<Frame>,
    bulk: mpsc::Sender<Frame>,
}

/// Connect to the target, and say how long it took to answer.
async fn connect_target(
    payload: &[u8],
    config: &RelayConfig,
) -> Result<(TcpStream, Duration), &'static str> {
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
    let asked = Instant::now();
    let stream = match (TcpStream::connect(target).await, config.dns_fallback) {
        (Err(err), Some(other)) if port == 53 && relay::is_down(&err) => {
            TcpStream::connect(other).await
        }
        (result, _) => result,
    };
    let stream = stream.map_err(|_| "connect failed")?;
    Ok((stream, asked.elapsed()))
}

/// Answers like a target would: an older relay refuses the name, and nothing breaks.
async fn tell_usage(id: u32, usage: &Usage, out: &Out) {
    let Some(answer) = usage.answer() else {
        let reason = b"not counted yet".to_vec();
        let _ = out
            .urgent
            .send(Frame::new(FrameKind::OpenError, id, reason))
            .await;
        return;
    };
    let _ = out
        .urgent
        .send(Frame::new(FrameKind::OpenOk, id, vec![]))
        .await;
    for frame in [
        Frame::new(FrameKind::Data, id, answer),
        Frame::new(FrameKind::Close, id, vec![]),
    ] {
        let _ = out.bulk.send(frame).await;
    }
}

async fn run_stream(open: Frame, state: AppState, mut input: mpsc::Receiver<Vec<u8>>, out: Out) {
    let id = open.stream_id;
    if parse_open_payload(&open.payload).is_ok_and(|(host, _)| host == USAGE_HOST) {
        return tell_usage(id, &state.usage, &out).await;
    }
    let dial = tokio::time::timeout(
        Duration::from_secs(10),
        connect_target(&open.payload, &state.config),
    );
    tokio::pin!(dial);
    // The client may send its first data at once. One piece is taken here, the rest
    // waits in the queue; the end of the queue means the client has given up.
    let mut early = None;
    let result = loop {
        tokio::select! {
            result = &mut dial => break result.unwrap_or(Err("connect failed")),
            data = input.recv(), if early.is_none() => {
                if data.is_none() {
                    let _ = out.bulk.send(Frame::new(FrameKind::Close, id, vec![])).await;
                    return;
                }
                early = data;
            }
        }
    };
    let (stream, answered) = match result {
        Ok(connected) => connected,
        Err(reason) => {
            let _ = out
                .urgent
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
    let origin = Origin {
        answered,
        place: stream
            .peer_addr()
            .ok()
            .and_then(|peer| state.places.find(peer.ip().to_canonical())),
    };
    if out
        .urgent
        .send(Frame::new(FrameKind::OpenOk, id, origin.to_bytes()))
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
                    .bulk
                    .send(Frame::new(FrameKind::Data, id, buf[..n].to_vec()))
                    .await
                    .is_err()
            {
                break;
            }
        }
    };
    let send = async {
        while let Some(data) = match early.take() {
            Some(data) => Some(data),
            None => input.recv().await,
        } {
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
    let _ = out
        .bulk
        .send(Frame::new(FrameKind::Close, id, vec![]))
        .await;
}
