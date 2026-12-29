//! Client tunnel: authenticated WebSocket over TLS to the relay.

use crate::auth;
use futures_util::{SinkExt, StreamExt};
use perde_core::frame::{Frame, FrameKind, open_payload};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, client_async};

/// Maximum bytes carried by one Data frame on the wire.
pub const CHUNK_SIZE: usize = 32_768;

/// Timeout for connecting and for the tunnel handshake.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Timeout for opening a stream through the relay.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// Timeout for one DNS lookup through the relay.
pub const DNS_TIMEOUT: Duration = Duration::from_secs(10);

/// Tunnel error.
#[derive(Debug)]
pub enum TunnelError {
    BadUrl(&'static str),
    Timeout(&'static str),
    Io(std::io::Error),
    Tls(String),
    WebSocket(String),
    AuthFailed,
    Protocol(String),
    Closed,
    OpenRefused(String),
}

impl fmt::Display for TunnelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadUrl(reason) => write!(f, "invalid tunnel url: {reason}"),
            Self::Timeout(stage) => write!(f, "tunnel {stage} timed out"),
            Self::Io(err) => write!(f, "tunnel io error: {err}"),
            Self::Tls(reason) => write!(f, "tunnel TLS error: {reason}"),
            Self::WebSocket(reason) => write!(f, "tunnel WebSocket error: {reason}"),
            Self::AuthFailed => write!(f, "relay rejected the tunnel token"),
            Self::Protocol(reason) => write!(f, "tunnel protocol error: {reason}"),
            Self::Closed => write!(f, "tunnel is closed"),
            Self::OpenRefused(reason) => write!(f, "relay refused the stream: {reason}"),
        }
    }
}

impl std::error::Error for TunnelError {}

impl From<std::io::Error> for TunnelError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Parsed tunnel URL: (uses_tls, host, port, path).
fn parse_url(url: &str) -> Result<(bool, String, u16, String), TunnelError> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or(TunnelError::BadUrl("missing scheme"))?;
    let (uses_tls, default_port) = match scheme {
        "wss" => (true, 443),
        "ws" => (false, 80),
        _ => return Err(TunnelError::BadUrl("scheme must be wss or ws")),
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, tail)) => (authority, format!("/{tail}")),
        None => (rest, "/".to_owned()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port_text)) => (
            host.to_owned(),
            port_text
                .parse::<u16>()
                .map_err(|_| TunnelError::BadUrl("invalid port"))?,
        ),
        None => (authority.to_owned(), default_port),
    };
    if host.is_empty() {
        return Err(TunnelError::BadUrl("missing host"));
    }
    Ok((uses_tls, host, port, path))
}

enum Command {
    Frame(Frame),
    Shutdown,
}

type OpenWaiters = Mutex<HashMap<u32, oneshot::Sender<Result<(), String>>>>;
type DnsWaiters = Mutex<HashMap<u32, oneshot::Sender<Vec<u8>>>>;
type StreamSenders = Mutex<HashMap<u32, mpsc::UnboundedSender<Vec<u8>>>>;

/// One authenticated tunnel to the relay.
pub struct Tunnel {
    cmd_tx: mpsc::UnboundedSender<Command>,
    streams: Arc<StreamSenders>,
    open_waiters: Arc<OpenWaiters>,
    dns_waiters: Arc<DnsWaiters>,
    next_id: AtomicU32,
    closed: Arc<AtomicBool>,
}

impl Tunnel {
    /// Connect to the relay at `url` and authenticate with `token`.
    pub async fn connect(url: &str, token: &str) -> Result<Self, TunnelError> {
        let (uses_tls, host, port, path) = parse_url(url)?;
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host.as_str(), port)))
            .await
            .map_err(|_| TunnelError::Timeout("connect"))??;
        let _ = tcp.set_nodelay(true);
        if uses_tls {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|err| TunnelError::Tls(err.to_string()))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
            let name = rustls::pki_types::ServerName::try_from(host.clone())
                .map_err(|_| TunnelError::BadUrl("invalid server name"))?;
            let tls_stream = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, tcp))
                .await
                .map_err(|_| TunnelError::Timeout("tls"))?
                .map_err(|err| TunnelError::Tls(err.to_string()))?;
            let request = format!("wss://{host}{path}");
            let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, client_async(request, tls_stream))
                .await
                .map_err(|_| TunnelError::Timeout("handshake"))?
                .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
            finish(ws, token).await
        } else {
            let request = format!("ws://{host}:{port}{path}");
            let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, client_async(request, tcp))
                .await
                .map_err(|_| TunnelError::Timeout("handshake"))?
                .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
            finish(ws, token).await
        }
    }

    fn send_command(&self, command: Command) -> Result<(), TunnelError> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(TunnelError::Closed);
        }
        self.cmd_tx.send(command).map_err(|_| TunnelError::Closed)
    }

    fn next_stream_id(&self) -> u32 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if id == 0 || id == u32::MAX {
            self.next_id.store(1, Ordering::Relaxed);
            return 1;
        }
        id
    }

    /// Open a TCP stream through the relay.
    pub async fn open_tcp(&self, host: &str, port: u16) -> Result<TcpStreamHandle, TunnelError> {
        let stream_id = self.next_stream_id();
        let (wait_tx, wait_rx) = oneshot::channel();
        self.open_waiters
            .lock()
            .expect("open waiters lock")
            .insert(stream_id, wait_tx);
        let (data_tx, data_rx) = mpsc::unbounded_channel();
        self.streams
            .lock()
            .expect("streams lock")
            .insert(stream_id, data_tx);
        let frame = Frame::new(FrameKind::Open, stream_id, open_payload(host, port));
        if let Err(err) = self.send_command(Command::Frame(frame)) {
            self.open_waiters
                .lock()
                .expect("open waiters lock")
                .remove(&stream_id);
            self.streams
                .lock()
                .expect("streams lock")
                .remove(&stream_id);
            return Err(err);
        }
        let Ok(Ok(result)) = tokio::time::timeout(OPEN_TIMEOUT, wait_rx).await else {
            self.open_waiters
                .lock()
                .expect("open waiters lock")
                .remove(&stream_id);
            self.streams
                .lock()
                .expect("streams lock")
                .remove(&stream_id);
            return Err(TunnelError::Timeout("open"));
        };
        match result {
            Ok(()) => Ok(TcpStreamHandle {
                stream_id,
                cmd_tx: self.cmd_tx.clone(),
                data_rx,
            }),
            Err(reason) => {
                self.streams
                    .lock()
                    .expect("streams lock")
                    .remove(&stream_id);
                Err(TunnelError::OpenRefused(reason))
            }
        }
    }

    /// Resolve a raw DNS query through the relay.
    pub async fn resolve(&self, query: &[u8]) -> Result<Vec<u8>, TunnelError> {
        let stream_id = self.next_stream_id();
        let (wait_tx, wait_rx) = oneshot::channel();
        self.dns_waiters
            .lock()
            .expect("dns waiters lock")
            .insert(stream_id, wait_tx);
        let frame = Frame::new(FrameKind::DnsQuery, stream_id, query.to_vec());
        if let Err(err) = self.send_command(Command::Frame(frame)) {
            self.dns_waiters
                .lock()
                .expect("dns waiters lock")
                .remove(&stream_id);
            return Err(err);
        }
        let Ok(Ok(payload)) = tokio::time::timeout(DNS_TIMEOUT, wait_rx).await else {
            self.dns_waiters
                .lock()
                .expect("dns waiters lock")
                .remove(&stream_id);
            return Err(TunnelError::Timeout("dns"));
        };
        if payload.is_empty() {
            Err(TunnelError::Protocol("empty dns answer".to_owned()))
        } else {
            Ok(payload)
        }
    }

    /// Close the tunnel and stop its tasks.
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::Relaxed) {
            let _ = self.cmd_tx.send(Command::Shutdown);
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.close();
    }
}

/// A TCP stream carried inside the tunnel.
#[derive(Debug)]
pub struct TcpStreamHandle {
    stream_id: u32,
    cmd_tx: mpsc::UnboundedSender<Command>,
    data_rx: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl TcpStreamHandle {
    /// Identifier of the stream inside the tunnel.
    #[must_use]
    pub fn stream_id(&self) -> u32 {
        self.stream_id
    }

    /// Send bytes to the target, chunked into Data frames of at most 32 768 bytes.
    pub fn send(&self, data: &[u8]) -> Result<(), TunnelError> {
        for chunk in data.chunks(CHUNK_SIZE) {
            let frame = Frame::new(FrameKind::Data, self.stream_id, chunk.to_vec());
            self.cmd_tx
                .send(Command::Frame(frame))
                .map_err(|_| TunnelError::Closed)?;
        }
        Ok(())
    }

    /// Receive the next chunk from the target; `None` when the stream closed.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.data_rx.recv().await
    }

    /// Close the stream on the relay.
    pub async fn close(mut self) {
        self.send_close();
    }

    fn send_close(&mut self) {
        let _ = self.cmd_tx.send(Command::Frame(Frame::new(
            FrameKind::Close,
            self.stream_id,
            Vec::new(),
        )));
    }
}

impl Drop for TcpStreamHandle {
    fn drop(&mut self) {
        self.send_close();
    }
}

async fn recv_frame<S>(
    ws: &mut WebSocketStream<S>,
    timeout: Duration,
    stage: &'static str,
) -> Result<Frame, TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let message = tokio::time::timeout(left, ws.next())
            .await
            .map_err(|_| TunnelError::Timeout(stage))?
            .ok_or(TunnelError::Closed)?
            .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
        match message {
            Message::Binary(bytes) => {
                return Frame::decode(&bytes).map_err(|err| TunnelError::Protocol(err.to_string()));
            }
            Message::Text(_) | Message::Ping(_) | Message::Pong(_) => {}
            Message::Close(_) => return Err(TunnelError::Closed),
            Message::Frame(_) => {}
        }
    }
}

async fn finish<S>(mut ws: WebSocketStream<S>, token: &str) -> Result<Tunnel, TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let challenge = recv_frame(&mut ws, CONNECT_TIMEOUT, "handshake").await?;
    if challenge.kind != FrameKind::Challenge || challenge.stream_id != 0 {
        return Err(TunnelError::Protocol("expected Challenge".to_owned()));
    }
    let proof = auth::proof(token, &challenge.payload);
    let auth_frame = Frame::new(FrameKind::Auth, 0, proof)
        .encode()
        .map_err(|err| TunnelError::Protocol(err.to_string()))?;
    ws.send(Message::Binary(auth_frame.into()))
        .await
        .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
    let reply = recv_frame(&mut ws, CONNECT_TIMEOUT, "handshake").await?;
    match reply.kind {
        FrameKind::AuthOk => {}
        FrameKind::AuthFail => return Err(TunnelError::AuthFailed),
        other => return Err(TunnelError::Protocol(format!("unexpected {other:?}"))),
    }

    let (mut sink, mut source) = ws.split();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<Command>();

    tokio::spawn(async move {
        while let Some(command) = cmd_rx.recv().await {
            match command {
                Command::Frame(frame) => {
                    let Ok(bytes) = frame.encode() else {
                        continue;
                    };
                    if sink.send(Message::Binary(bytes.into())).await.is_err() {
                        break;
                    }
                }
                Command::Shutdown => {
                    let _ = sink.close().await;
                    break;
                }
            }
        }
    });

    let streams: Arc<StreamSenders> = Arc::new(Mutex::new(HashMap::new()));
    let open_waiters: Arc<OpenWaiters> = Arc::new(Mutex::new(HashMap::new()));
    let dns_waiters: Arc<DnsWaiters> = Arc::new(Mutex::new(HashMap::new()));
    let closed = Arc::new(AtomicBool::new(false));
    let reader = (
        Arc::clone(&streams),
        Arc::clone(&open_waiters),
        Arc::clone(&dns_waiters),
        Arc::clone(&closed),
    );
    tokio::spawn(async move {
        let (streams, open_waiters, dns_waiters, closed) = reader;
        while let Some(message) = source.next().await {
            let Ok(message) = message else {
                break;
            };
            let Message::Binary(bytes) = message else {
                continue;
            };
            let Ok(frame) = Frame::decode(&bytes) else {
                break;
            };
            match frame.kind {
                FrameKind::OpenOk => {
                    if let Some(waiter) = open_waiters
                        .lock()
                        .expect("open waiters lock")
                        .remove(&frame.stream_id)
                    {
                        let _ = waiter.send(Ok(()));
                    }
                }
                FrameKind::OpenError => {
                    if let Some(waiter) = open_waiters
                        .lock()
                        .expect("open waiters lock")
                        .remove(&frame.stream_id)
                    {
                        let _ =
                            waiter.send(Err(String::from_utf8_lossy(&frame.payload).into_owned()));
                    }
                }
                FrameKind::Data => {
                    if let Some(sender) =
                        streams.lock().expect("streams lock").get(&frame.stream_id)
                    {
                        let _ = sender.send(frame.payload);
                    }
                }
                FrameKind::Close => {
                    streams
                        .lock()
                        .expect("streams lock")
                        .remove(&frame.stream_id);
                }
                FrameKind::DnsResponse => {
                    if let Some(waiter) = dns_waiters
                        .lock()
                        .expect("dns waiters lock")
                        .remove(&frame.stream_id)
                    {
                        let _ = waiter.send(frame.payload);
                    }
                }
                FrameKind::Pad => {}
                _ => {}
            }
        }
        closed.store(true, Ordering::Relaxed);
        streams.lock().expect("streams lock").clear();
        open_waiters.lock().expect("open waiters lock").clear();
        dns_waiters.lock().expect("dns waiters lock").clear();
    });

    Ok(Tunnel {
        cmd_tx,
        streams,
        open_waiters,
        dns_waiters,
        next_id: AtomicU32::new(1),
        closed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use perde_core::MAX_PAYLOAD;
    use perde_core::frame::parse_open_payload;
    use std::net::SocketAddr;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    fn nonce(seed: u8) -> Vec<u8> {
        vec![seed; 32]
    }

    async fn send_frame<S>(ws: &mut WebSocketStream<S>, frame: Frame)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        ws.send(Message::Binary(frame.encode().unwrap().into()))
            .await
            .unwrap();
    }

    async fn next_frame<S>(ws: &mut WebSocketStream<S>) -> Option<Frame>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        loop {
            match ws.next().await? {
                Ok(Message::Binary(bytes)) => return Some(Frame::decode(&bytes).unwrap()),
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    async fn fake_relay(token: &'static str) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let Ok(mut ws) = accept_async(tcp).await else {
                        return;
                    };
                    send_frame(&mut ws, Frame::new(FrameKind::Challenge, 0, nonce(5))).await;
                    let Some(auth_frame) = next_frame(&mut ws).await else {
                        return;
                    };
                    let expected = auth::proof(token, &nonce(5));
                    if auth_frame.kind != FrameKind::Auth || auth_frame.payload != expected {
                        send_frame(&mut ws, Frame::new(FrameKind::AuthFail, 0, Vec::new())).await;
                        return;
                    }
                    send_frame(&mut ws, Frame::new(FrameKind::AuthOk, 0, Vec::new())).await;
                    while let Some(frame) = next_frame(&mut ws).await {
                        match frame.kind {
                            FrameKind::Open => {
                                let Ok((host, _port)) = parse_open_payload(&frame.payload) else {
                                    send_frame(
                                        &mut ws,
                                        Frame::new(
                                            FrameKind::OpenError,
                                            frame.stream_id,
                                            b"bad".to_vec(),
                                        ),
                                    )
                                    .await;
                                    continue;
                                };
                                if host == "refuse.example" {
                                    send_frame(
                                        &mut ws,
                                        Frame::new(
                                            FrameKind::OpenError,
                                            frame.stream_id,
                                            b"refused".to_vec(),
                                        ),
                                    )
                                    .await;
                                    continue;
                                }
                                send_frame(
                                    &mut ws,
                                    Frame::new(FrameKind::OpenOk, frame.stream_id, Vec::new()),
                                )
                                .await;
                            }
                            FrameKind::Data => {
                                send_frame(
                                    &mut ws,
                                    Frame::new(FrameKind::Data, frame.stream_id, frame.payload),
                                )
                                .await;
                            }
                            FrameKind::Close => {
                                send_frame(
                                    &mut ws,
                                    Frame::new(FrameKind::Close, frame.stream_id, Vec::new()),
                                )
                                .await;
                            }
                            FrameKind::DnsQuery => {
                                let mut answer = b"answer:".to_vec();
                                answer.extend_from_slice(&frame.payload);
                                send_frame(
                                    &mut ws,
                                    Frame::new(FrameKind::DnsResponse, frame.stream_id, answer),
                                )
                                .await;
                            }
                            _ => {}
                        }
                    }
                });
            }
        });
        addr
    }

    #[test]
    fn parses_tunnel_urls() {
        assert_eq!(
            parse_url("wss://perde.example/tunnel").unwrap(),
            (true, "perde.example".to_owned(), 443, "/tunnel".to_owned())
        );
        assert_eq!(
            parse_url("wss://perde.example:9443/a/b").unwrap(),
            (true, "perde.example".to_owned(), 9443, "/a/b".to_owned())
        );
        assert_eq!(
            parse_url("ws://127.0.0.1:8080/tunnel").unwrap(),
            (false, "127.0.0.1".to_owned(), 8080, "/tunnel".to_owned())
        );
        assert_eq!(
            parse_url("wss://perde.example").unwrap(),
            (true, "perde.example".to_owned(), 443, "/".to_owned())
        );
        assert!(matches!(
            parse_url("https://x/tunnel"),
            Err(TunnelError::BadUrl(_))
        ));
        assert!(matches!(
            parse_url("no-scheme"),
            Err(TunnelError::BadUrl(_))
        ));
        assert!(matches!(
            parse_url("wss://host:abc/tunnel"),
            Err(TunnelError::BadUrl(_))
        ));
        assert!(matches!(
            parse_url("wss:///tunnel"),
            Err(TunnelError::BadUrl(_))
        ));
    }

    #[tokio::test]
    async fn handshake_with_right_token_succeeds() {
        let addr = fake_relay("dogru-anahtar").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "dogru-anahtar")
            .await
            .expect("connect");
        tunnel.close();
    }

    #[tokio::test]
    async fn handshake_with_wrong_token_fails() {
        let addr = fake_relay("dogru-anahtar").await;
        let result = Tunnel::connect(&format!("ws://{addr}/tunnel"), "yanlis-anahtar").await;
        assert!(matches!(result, Err(TunnelError::AuthFailed)));
    }

    #[tokio::test]
    async fn open_tcp_echoes_data_through_fake_relay() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        let mut handle = tunnel.open_tcp("example.com", 80).await.expect("open");
        assert_eq!(handle.stream_id(), 1);
        handle.send(b"merhaba").unwrap();
        assert_eq!(handle.recv().await, Some(b"merhaba".to_vec()));
        handle.close().await;
    }

    #[tokio::test]
    async fn open_refused_is_a_typed_error() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        let result = tunnel.open_tcp("refuse.example", 80).await;
        match result {
            Err(TunnelError::OpenRefused(reason)) => assert_eq!(reason, "refused"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn resolve_returns_stub_dns_answer() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        let answer = tunnel.resolve(b"soru").await.expect("dns");
        assert_eq!(answer, b"answer:soru");
    }

    #[tokio::test]
    async fn stream_ids_are_never_reused() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        let first = tunnel.open_tcp("a.example", 80).await.expect("first");
        let second = tunnel.open_tcp("b.example", 443).await.expect("second");
        let dns_id = tunnel.next_stream_id();
        assert_ne!(first.stream_id(), second.stream_id());
        assert_ne!(dns_id, first.stream_id());
        assert_ne!(dns_id, second.stream_id());
        assert!(first.stream_id() >= 1);
    }

    #[tokio::test]
    async fn send_chunks_at_most_chunk_size() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        let mut handle = tunnel.open_tcp("chunk.example", 80).await.expect("open");
        let big = vec![7u8; CHUNK_SIZE + 10];
        handle.send(&big).unwrap();
        let mut received = Vec::new();
        while received.len() < big.len() {
            let chunk = handle.recv().await.expect("chunk");
            assert!(chunk.len() <= MAX_PAYLOAD);
            received.extend_from_slice(&chunk);
        }
        assert_eq!(received, big);
    }

    #[tokio::test]
    async fn closed_tunnel_rejects_new_operations() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        tunnel.close();
        let result = tunnel.open_tcp("example.com", 80).await;
        assert!(matches!(
            result,
            Err(TunnelError::Closed | TunnelError::Timeout(_))
        ));
    }
}
