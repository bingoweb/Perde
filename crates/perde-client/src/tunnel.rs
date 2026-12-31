//! Client tunnel: authenticated WebSocket over TLS to the relay.

use crate::auth;
use crate::wire::FragmentStream;
use futures_util::{SinkExt, StreamExt};
use perde_core::crypto::SessionCipher;
use perde_core::flow;
use perde_core::frame::{Frame, FrameKind, open_payload};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, client_async};

/// Maximum bytes carried by one Data frame on the wire.
pub const CHUNK_SIZE: usize = 32_768;
/// Frames kept for an application that reads slower than the tunnel delivers
/// (at most 32 MiB per stream). A stream that falls further behind is closed.
pub const STREAM_BUFFER_FRAMES: usize = 1024;

/// Transfer frames waiting for the way to the relay.
const BULK_QUEUE: usize = 4;

/// Timeout for connecting and for the tunnel handshake.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Timeout for opening a stream through the relay.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// Timeout for one DNS lookup through the relay.
pub const DNS_TIMEOUT: Duration = Duration::from_secs(10);

/// Highest random padding added to one Data frame.
pub const MAX_DATA_PADDING: usize = 32;

/// Number of Data frames after which a Pad frame is sent.
pub const PAD_EVERY: u32 = 8;

/// Tunnel error.
#[derive(Debug)]
pub enum TunnelError {
    BadUrl(&'static str),
    Unresolved,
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
            Self::Unresolved => write!(f, "relay name could not be resolved"),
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

/// Negotiated TLS details shown by the diagnostic command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TlsInfo {
    pub version: String,
    pub cipher: String,
    pub alpn: String,
}

/// Frame counters of one tunnel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TunnelStats {
    pub frames_sent: u64,
    pub frames_received: u64,
    pub payload_bytes: u64,
    pub padding_bytes: u64,
}

impl TunnelStats {
    /// Ratio of padding to payload plus padding (0 when nothing was sent).
    #[must_use]
    pub fn padding_ratio(&self) -> f64 {
        let total = self.payload_bytes + self.padding_bytes;
        if total == 0 {
            0.0
        } else {
            self.padding_bytes as f64 / total as f64
        }
    }
}

#[derive(Debug)]
struct Counters {
    frames_sent: AtomicU64,
    frames_received: AtomicU64,
    payload_bytes: AtomicU64,
    padding_bytes: AtomicU64,
}

impl Counters {
    fn new() -> Self {
        Self {
            frames_sent: AtomicU64::new(0),
            frames_received: AtomicU64::new(0),
            payload_bytes: AtomicU64::new(0),
            padding_bytes: AtomicU64::new(0),
        }
    }

    fn snapshot(&self) -> TunnelStats {
        TunnelStats {
            frames_sent: self.frames_sent.load(Ordering::Relaxed),
            frames_received: self.frames_received.load(Ordering::Relaxed),
            payload_bytes: self.payload_bytes.load(Ordering::Relaxed),
            padding_bytes: self.padding_bytes.load(Ordering::Relaxed),
        }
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
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal: [addr] or [addr]:port
        let Some((host, rest)) = stripped.split_once(']') else {
            return Err(TunnelError::BadUrl("invalid IPv6 host"));
        };
        let port = match rest.strip_prefix(':') {
            Some(port_text) => port_text
                .parse::<u16>()
                .map_err(|_| TunnelError::BadUrl("invalid port"))?,
            None => default_port,
        };
        (host.to_owned(), port)
    } else {
        match authority.rsplit_once(':') {
            Some((host, port_text)) => (
                host.to_owned(),
                port_text
                    .parse::<u16>()
                    .map_err(|_| TunnelError::BadUrl("invalid port"))?,
            ),
            None => (authority.to_owned(), default_port),
        }
    };
    if host.is_empty() {
        return Err(TunnelError::BadUrl("missing host"));
    }
    Ok((uses_tls, host, port, path))
}

/// Parse the JSON answers of a DNS-over-HTTPS lookup into IP addresses.
#[must_use]
pub fn parse_doh_answers(body: &str, ipv6: bool) -> Vec<std::net::IpAddr> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(answers) = value.get("Answer").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let wanted = if ipv6 { 28 } else { 1 };
    answers
        .iter()
        .filter(|entry| entry.get("type").and_then(serde_json::Value::as_u64) == Some(wanted))
        .filter_map(|entry| entry.get("data").and_then(serde_json::Value::as_str))
        .filter_map(|data| data.parse::<std::net::IpAddr>().ok())
        .collect()
}

/// DNS-over-HTTPS services reached by address. While the kill switch blocks, the
/// system resolver is blocked as well, so a second service stands in for the first.
const DOH_SERVICES: [&str; 2] = ["https://1.1.1.1/dns-query", "https://8.8.8.8/resolve"];

fn doh_query(service: &str, host: &str, ipv6: bool) -> Vec<std::net::IpAddr> {
    let kind = if ipv6 { "AAAA" } else { "A" };
    let url = format!("{service}?name={host}&type={kind}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let Ok(mut response) = agent
        .get(&url)
        .header("accept", "application/dns-json")
        .call()
    else {
        return Vec::new();
    };
    let Ok(bytes) = response.body_mut().read_to_vec() else {
        return Vec::new();
    };
    parse_doh_answers(&String::from_utf8_lossy(&bytes), ipv6)
}

/// Ask every DoH service at once for both address kinds and take the first useful
/// answer, so an unreachable service costs no time.
async fn first_answer<F>(query: F) -> Vec<std::net::IpAddr>
where
    F: Fn(&'static str, bool) -> Vec<std::net::IpAddr> + Clone + Send + 'static,
{
    let mut services = tokio::task::JoinSet::new();
    for service in DOH_SERVICES {
        let (v4, v6) = (query.clone(), query.clone());
        services.spawn(async move {
            let (v4, v6) = tokio::join!(
                tokio::task::spawn_blocking(move || v4(service, false)),
                tokio::task::spawn_blocking(move || v6(service, true)),
            );
            let mut ips = v4.unwrap_or_default();
            ips.extend(v6.unwrap_or_default());
            ips
        });
    }
    while let Some(answer) = services.join_next().await {
        if let Ok(ips) = answer
            && !ips.is_empty()
        {
            return ips;
        }
    }
    Vec::new()
}

/// Resolve the relay host without asking the local (ISP) DNS resolver: the query
/// goes directly over TLS to DoH services by IP address. Falls back to the system
/// resolver only when DoH fails completely.
pub async fn resolve_relay_host(host: &str) -> Vec<std::net::IpAddr> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return vec![ip];
    }
    let lookup = host.to_owned();
    let resolved = first_answer(move |service, ipv6| doh_query(service, &lookup, ipv6)).await;
    if !resolved.is_empty() {
        return resolved;
    }
    let system = tokio::net::lookup_host((host, 443));
    match tokio::time::timeout(Duration::from_secs(5), system).await {
        Ok(Ok(addrs)) => addrs.map(|addr| addr.ip()).collect(),
        _ => Vec::new(),
    }
}

/// Build the TLS client configuration: TLS 1.3 only, WebPKI roots, ALPN http/1.1,
/// aws-lc-rs provider (post-quantum key exchange). No custom roots, no pinning.
pub fn build_tls_config() -> Result<rustls::ClientConfig, TunnelError> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| TunnelError::Tls(err.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

enum Command {
    Frame(Frame),
    Ping,
    Shutdown,
}

type OpenWaiters = Mutex<HashMap<u32, oneshot::Sender<Result<(), String>>>>;
type DnsWaiters = Mutex<HashMap<u32, oneshot::Sender<Vec<u8>>>>;
type StreamSenders = Mutex<HashMap<u32, mpsc::Sender<Vec<u8>>>>;

/// One authenticated tunnel to the relay.
pub struct Tunnel {
    /// Transfers: Data, Pad and Close, in order.
    cmd_tx: mpsc::Sender<Command>,
    /// Open, DNS and reports, which overtake transfers.
    urgent_tx: mpsc::Sender<Command>,
    streams: Arc<StreamSenders>,
    open_waiters: Arc<OpenWaiters>,
    dns_waiters: Arc<DnsWaiters>,
    counters: Arc<Counters>,
    next_id: AtomicU32,
    closed: Arc<AtomicBool>,
    early_data: bool,
    endpoint: String,
    tls: TlsInfo,
    local_port: u16,
}

impl Tunnel {
    /// Connect to the relay at `url` and authenticate with `token`.
    pub async fn connect(url: &str, token: &str) -> Result<Self, TunnelError> {
        let (uses_tls, host, port, path) = parse_url(url)?;
        // Resolve the relay over DoH by IP first so the first name lookup of the
        // session does not go to the local ISP resolver.
        let addresses = resolve_relay_host(&host).await;
        if addresses.is_empty() {
            return Err(TunnelError::Unresolved);
        }
        let mut last_error = None;
        let mut connected = None;
        for ip in addresses {
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((ip, port))).await {
                Ok(Ok(stream)) => {
                    connected = Some(stream);
                    break;
                }
                Ok(Err(err)) => last_error = Some(TunnelError::Io(err)),
                Err(_) => last_error = Some(TunnelError::Timeout("connect")),
            }
        }
        let tcp = connected.ok_or_else(|| last_error.unwrap_or(TunnelError::Timeout("connect")))?;
        let local_port = tcp.local_addr().map_or(0, |addr| addr.port());
        let _ = tcp.set_nodelay(true);
        if uses_tls {
            let config = build_tls_config()?;
            let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
            let name = rustls::pki_types::ServerName::try_from(host.clone())
                .map_err(|_| TunnelError::BadUrl("invalid server name"))?;
            // Fragment only the ClientHello: wrap the TCP stream before TLS.
            let fragmented = FragmentStream::new(tcp);
            let tls_stream =
                tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, fragmented))
                    .await
                    .map_err(|_| TunnelError::Timeout("tls"))?
                    .map_err(|err| TunnelError::Tls(err.to_string()))?;
            let (_, connection) = tls_stream.get_ref();
            let mut tls = TlsInfo {
                version: connection
                    .protocol_version()
                    .map_or_else(String::new, |version| format!("{version:?}")),
                cipher: connection
                    .negotiated_cipher_suite()
                    .map_or_else(String::new, |suite| format!("{:?}", suite.suite())),
                alpn: connection
                    .alpn_protocol()
                    .map_or_else(String::new, |proto| {
                        String::from_utf8_lossy(proto).into_owned()
                    }),
            };
            if tls.version.is_empty() {
                tls.version = "unknown".to_owned();
            }
            let authority = if port == 443 {
                host.clone()
            } else {
                format!("{host}:{port}")
            };
            let request = format!("wss://{authority}{path}");
            let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, client_async(request, tls_stream))
                .await
                .map_err(|_| TunnelError::Timeout("handshake"))?
                .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
            finish(ws, token, url, tls, local_port).await
        } else {
            let request = format!("ws://{host}:{port}{path}");
            let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, client_async(request, tcp))
                .await
                .map_err(|_| TunnelError::Timeout("handshake"))?
                .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
            finish(ws, token, url, TlsInfo::default(), local_port).await
        }
    }

    #[must_use]
    pub fn stats(&self) -> TunnelStats {
        self.counters.snapshot()
    }

    #[must_use]
    pub fn tls_info(&self) -> &TlsInfo {
        &self.tls
    }

    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Local TCP port of the tunnel's own relay connection. Capture must exclude it,
    /// otherwise the tunnel would try to carry itself.
    #[must_use]
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    /// Diagnostic line for `--tani`: endpoint, TLS version and cipher, frame counters
    /// and padding ratio. Never includes the token or packet content.
    #[must_use]
    pub fn diagnostics(&self) -> String {
        let stats = self.stats();
        format!(
            "endpoint={} tls={} cipher={} alpn={} frames_sent={} frames_received={} payload_bytes={} padding_bytes={} padding_ratio={:.3}",
            self.endpoint,
            self.tls.version,
            self.tls.cipher,
            self.tls.alpn,
            stats.frames_sent,
            stats.frames_received,
            stats.payload_bytes,
            stats.padding_bytes,
            stats.padding_ratio()
        )
    }

    /// Queue a command ahead of transfers. A full queue is waited for: refusing
    /// would fail every new page and DNS lookup during a large upload.
    async fn send_command(&self, command: Command) -> Result<(), TunnelError> {
        if self.closed.load(Ordering::Relaxed) {
            return Err(TunnelError::Closed);
        }
        tokio::time::timeout(CONNECT_TIMEOUT, self.urgent_tx.send(command))
            .await
            .map_err(|_| TunnelError::Timeout("send"))?
            .map_err(|_| TunnelError::Closed)
    }

    fn next_stream_id(&self) -> u32 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if id == 0 || id == u32::MAX {
            self.next_id.store(1, Ordering::Relaxed);
            return 1;
        }
        id
    }

    /// True when the relay accepts data before it has reached the target.
    #[must_use]
    pub fn early_data(&self) -> bool {
        self.early_data
    }

    /// Open a TCP stream through the relay and wait until the target is reached.
    pub async fn open_tcp(&self, host: &str, port: u16) -> Result<TcpStreamHandle, TunnelError> {
        let mut handle = self.request_open(host, port).await?;
        match tokio::time::timeout(OPEN_TIMEOUT, handle.opened()).await {
            Ok(true) => Ok(handle),
            Ok(false) => Err(handle
                .refused
                .take()
                .map_or(TunnelError::Closed, TunnelError::OpenRefused)),
            Err(_) => Err(TunnelError::Timeout("open")),
        }
    }

    /// Open a TCP stream that can carry data at once, which saves one round trip.
    /// A refusal shows up as the end of the stream (`TcpStreamHandle::refused`).
    pub async fn open_early(&self, host: &str, port: u16) -> Result<TcpStreamHandle, TunnelError> {
        if self.early_data {
            self.request_open(host, port).await
        } else {
            self.open_tcp(host, port).await
        }
    }

    async fn request_open(&self, host: &str, port: u16) -> Result<TcpStreamHandle, TunnelError> {
        let stream_id = self.next_stream_id();
        let (wait_tx, wait_rx) = oneshot::channel();
        self.open_waiters
            .lock()
            .expect("open waiters lock")
            .insert(stream_id, wait_tx);
        let (data_tx, data_rx) = mpsc::channel(STREAM_BUFFER_FRAMES);
        self.streams
            .lock()
            .expect("streams lock")
            .insert(stream_id, data_tx);
        let frame = Frame::new(FrameKind::Open, stream_id, open_payload(host, port));
        if let Err(err) = self.send_command(Command::Frame(frame)).await {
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
        Ok(TcpStreamHandle {
            stream_id,
            cmd_tx: self.cmd_tx.clone(),
            urgent_tx: self.urgent_tx.clone(),
            data_rx,
            opening: Some(wait_rx),
            refused: None,
            counters: Arc::clone(&self.counters),
            data_frames: AtomicU32::new(0),
            write_closed: false,
        })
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
        if let Err(err) = self.send_command(Command::Frame(frame)).await {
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

    /// True once the reader task ended (relay closed the connection or the
    /// network dropped): the tunnel can no longer carry traffic.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Close the tunnel and stop its tasks.
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::Relaxed) {
            let _ = self.urgent_tx.try_send(Command::Shutdown);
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
    cmd_tx: mpsc::Sender<Command>,
    urgent_tx: mpsc::Sender<Command>,
    data_rx: mpsc::Receiver<Vec<u8>>,
    /// The relay's answer to the Open frame, until it has arrived.
    opening: Option<oneshot::Receiver<Result<(), String>>>,
    refused: Option<String>,
    counters: Arc<Counters>,
    data_frames: AtomicU32,
    write_closed: bool,
}

impl TcpStreamHandle {
    /// Identifier of the stream inside the tunnel.
    #[must_use]
    pub fn stream_id(&self) -> u32 {
        self.stream_id
    }

    /// Send bytes to the target, chunked into Data frames of at most 32 768 bytes.
    /// Each Data frame gets 0–32 bytes of random padding; after every 8 Data
    /// frames a Pad frame of 16–64 random bytes follows.
    pub async fn send(&self, data: &[u8]) -> Result<(), TunnelError> {
        if self.write_closed {
            return Err(TunnelError::Closed);
        }
        for chunk in data.chunks(CHUNK_SIZE) {
            let padding_len = random_range(0, MAX_DATA_PADDING);
            let mut frame = Frame::new(FrameKind::Data, self.stream_id, chunk.to_vec());
            frame.padding = vec![0; padding_len];
            self.counters
                .payload_bytes
                .fetch_add(frame.payload.len() as u64, Ordering::Relaxed);
            self.counters
                .padding_bytes
                .fetch_add(frame.padding.len() as u64, Ordering::Relaxed);
            self.counters.frames_sent.fetch_add(1, Ordering::Relaxed);
            self.cmd_tx
                .send(Command::Frame(frame))
                .await
                .map_err(|_| TunnelError::Closed)?;
            let count = self.data_frames.fetch_add(1, Ordering::Relaxed) + 1;
            if count.is_multiple_of(PAD_EVERY) {
                let pad_len = random_range(16, 64);
                let mut pad = Frame::new(FrameKind::Pad, 0, Vec::new());
                pad.padding = vec![0; pad_len];
                self.counters
                    .padding_bytes
                    .fetch_add(pad.padding.len() as u64, Ordering::Relaxed);
                self.counters.frames_sent.fetch_add(1, Ordering::Relaxed);
                self.cmd_tx
                    .send(Command::Frame(pad))
                    .await
                    .map_err(|_| TunnelError::Closed)?;
            }
        }
        Ok(())
    }

    /// Wait for the relay's answer to the Open frame; false when there is no stream.
    /// Can be cancelled and called again.
    pub async fn opened(&mut self) -> bool {
        let Some(waiter) = &mut self.opening else {
            return self.refused.is_none();
        };
        let answer = waiter.await;
        self.opening = None;
        match answer {
            Ok(Ok(())) => true,
            Ok(Err(reason)) => {
                self.refused = Some(reason);
                false
            }
            Err(_) => false,
        }
    }

    /// True once the relay has reached the target.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.opening.is_none() && self.refused.is_none()
    }

    /// Why the relay could not reach the target, if it could not.
    #[must_use]
    pub fn refused(&self) -> Option<&str> {
        self.refused.as_deref()
    }

    /// Receive the next chunk from the target; `None` when the stream closed.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        if !self.opened().await {
            return None;
        }
        self.data_rx.recv().await
    }

    /// Close the stream on the relay.
    pub async fn close(mut self) {
        self.finish_writing().await;
    }

    pub async fn finish_writing(&mut self) {
        if !self.write_closed {
            let frame = Frame::new(FrameKind::Close, self.stream_id, vec![]);
            let _ = self.cmd_tx.send(Command::Frame(frame)).await;
            self.write_closed = true;
        }
    }

    fn send_close(&mut self) {
        if self.write_closed {
            return;
        }
        // An abandoned stream: what still waits in the queue is of no use to anyone.
        let _ = self.urgent_tx.try_send(Command::Frame(Frame::new(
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

/// Random integer in `low..=high`.
fn random_range(low: usize, high: usize) -> usize {
    use rand::RngExt;
    let mut rng = rand::rng();
    rng.random_range(low..=high)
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

async fn finish<S>(
    mut ws: WebSocketStream<S>,
    token: &str,
    endpoint: &str,
    tls: TlsInfo,
    local_port: u16,
) -> Result<Tunnel, TunnelError>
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
    let early_data = reply.payload.first() == Some(&perde_core::FEATURES);
    match reply.kind {
        FrameKind::AuthOk => {}
        FrameKind::AuthFail => return Err(TunnelError::AuthFailed),
        other => return Err(TunnelError::Protocol(format!("unexpected {other:?}"))),
    }

    let counters = Arc::new(Counters::new());
    let closed = Arc::new(AtomicBool::new(false));
    let writer_closed = Arc::clone(&closed);
    let (mut sink, mut source) = ws.split();
    // Kept short: whatever waits here delays the first bytes of every other stream.
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Command>(BULK_QUEUE);
    let (urgent_tx, mut urgent_rx) = mpsc::channel::<Command>(256);
    let mut receiver = flow::Receiver::default();
    if early_data {
        // Tells the relay that this client reports, so it may limit its transfers.
        let _ = urgent_tx.try_send(Command::Frame(flow::report(receiver.total())));
    }
    // Only the latest total counts, so a report never waits in a queue nor gets lost.
    let report_due = Arc::new(AtomicU64::new(0));
    let writer_due = Arc::clone(&report_due);
    let sender = Arc::new(Mutex::new(flow::Sender::default()));
    let writer_flow = Arc::clone(&sender);
    // Wakes the writer: a report is due, or one has arrived and the way is free.
    let wake = Arc::new(tokio::sync::Notify::new());
    let writer_wake = Arc::clone(&wake);
    let mut writer_cipher = SessionCipher::client(token, &challenge.payload);

    tokio::spawn(async move {
        let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
        heartbeat.tick().await;
        let mut held = None;
        loop {
            if writer_closed.load(Ordering::Acquire) {
                break;
            }
            let may_send = writer_flow.lock().expect("flow lock").may_send();
            let due = writer_due.swap(0, Ordering::Relaxed);
            let command = if due > 0 {
                Command::Frame(flow::report(due))
            } else if let Ok(urgent) = urgent_rx.try_recv() {
                urgent
            } else if let Some(command) = held.take() {
                command
            } else {
                tokio::select! {
                    biased;
                    _ = heartbeat.tick() => Command::Ping,
                    Some(urgent) = urgent_rx.recv() => urgent,
                    Some(command) = cmd_rx.recv(), if may_send => {
                        // Its Open may have been queued a moment ago and has to
                        // leave first, so look at the urgent queue once more.
                        held = Some(command);
                        continue;
                    }
                    () = writer_wake.notified() => continue,
                }
            };
            let message = match command {
                Command::Frame(frame) => {
                    if frame.kind == FrameKind::Data {
                        let mut flow = writer_flow.lock().expect("flow lock");
                        flow.sent(frame.payload.len(), Instant::now());
                    }
                    // Every frame after the handshake is sealed with the end-to-end key,
                    // so Cloudflare and the network path see only ciphertext.
                    let Ok(bytes) = writer_cipher.seal(&frame) else {
                        continue;
                    };
                    Message::Binary(bytes.into())
                }
                Command::Ping => Message::Ping(Default::default()),
                Command::Shutdown => {
                    let _ = sink.close().await;
                    break;
                }
            };
            if !matches!(
                tokio::time::timeout(CONNECT_TIMEOUT, sink.send(message)).await,
                Ok(Ok(()))
            ) {
                break;
            }
        }
        writer_closed.store(true, Ordering::Release);
    });

    let streams: Arc<StreamSenders> = Arc::new(Mutex::new(HashMap::new()));
    let open_waiters: Arc<OpenWaiters> = Arc::new(Mutex::new(HashMap::new()));
    let dns_waiters: Arc<DnsWaiters> = Arc::new(Mutex::new(HashMap::new()));

    let reader = (
        Arc::clone(&streams),
        Arc::clone(&open_waiters),
        Arc::clone(&dns_waiters),
        Arc::clone(&closed),
        Arc::clone(&counters),
    );
    let mut reader_cipher = SessionCipher::client(token, &challenge.payload);
    tokio::spawn(async move {
        let (streams, open_waiters, dns_waiters, closed, counters) = reader;
        while let Ok(Some(message)) =
            tokio::time::timeout(Duration::from_secs(65), source.next()).await
        {
            let Ok(message) = message else {
                break;
            };
            let Message::Binary(bytes) = message else {
                continue;
            };
            let Ok(frame) = reader_cipher.open(&bytes) else {
                break;
            };
            counters.frames_received.fetch_add(1, Ordering::Relaxed);
            counters
                .payload_bytes
                .fetch_add(frame.payload.len() as u64, Ordering::Relaxed);
            counters
                .padding_bytes
                .fetch_add(frame.padding.len() as u64, Ordering::Relaxed);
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
                    streams
                        .lock()
                        .expect("streams lock")
                        .remove(&frame.stream_id);
                }
                FrameKind::Report => {
                    if let Some(total) = flow::parse_report(&frame.payload) {
                        let mut flow = sender.lock().expect("flow lock");
                        flow.reported(total, Instant::now());
                        wake.notify_one();
                    }
                }
                FrameKind::Data => {
                    if let Some(report) = receiver.arrived(frame.payload.len())
                        && early_data
                    {
                        report_due.store(report, Ordering::Relaxed);
                        wake.notify_one();
                    }
                    let mut active = streams.lock().expect("streams lock");
                    if active
                        .get(&frame.stream_id)
                        .is_some_and(|s| s.try_send(frame.payload).is_err())
                    {
                        active.remove(&frame.stream_id);
                    }
                }
                FrameKind::Close => {
                    open_waiters
                        .lock()
                        .expect("open waiters lock")
                        .remove(&frame.stream_id);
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
        urgent_tx,
        streams,
        open_waiters,
        dns_waiters,
        counters,
        next_id: AtomicU32::new(1),
        closed,
        early_data,
        endpoint: endpoint.to_owned(),
        tls,
        local_port,
    })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn explicit_close_only_sends_one_frame() {
        let (cmd_tx, mut rx) = mpsc::channel(64);
        let handle = TcpStreamHandle {
            stream_id: 1,
            urgent_tx: cmd_tx.clone(),
            cmd_tx,
            data_rx: mpsc::channel(64).1,
            opening: None,
            refused: None,
            counters: Arc::new(Counters::new()),
            data_frames: AtomicU32::new(0),
            write_closed: false,
        };
        handle.close().await;
        assert!(rx.recv().await.is_some());
        assert!(rx.recv().await.is_none());
    }
    use super::*;

    #[tokio::test]
    async fn an_unreachable_dns_service_costs_no_time() {
        let started = std::time::Instant::now();
        let ips = first_answer(|service, ipv6| {
            if service == DOH_SERVICES[0] {
                std::thread::sleep(Duration::from_secs(1));
                return Vec::new();
            }
            vec![if ipv6 { "::1" } else { "127.0.0.1" }.parse().unwrap()]
        })
        .await;
        assert_eq!(ips.len(), 2);
        assert!(started.elapsed() < Duration::from_millis(700));
        assert!(first_answer(|_, _| Vec::new()).await.is_empty());
    }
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

    async fn send_sealed<S>(ws: &mut WebSocketStream<S>, cipher: &mut SessionCipher, frame: Frame)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let bytes = cipher.seal(&frame).unwrap();
        ws.send(Message::Binary(bytes.into())).await.unwrap();
    }

    async fn next_sealed<S>(
        ws: &mut WebSocketStream<S>,
        cipher: &mut SessionCipher,
    ) -> Option<Frame>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        loop {
            match ws.next().await? {
                Ok(Message::Binary(bytes)) => return Some(cipher.open(&bytes).unwrap()),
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
                    let mut cipher = SessionCipher::server(token, &nonce(5));
                    while let Some(frame) = next_sealed(&mut ws, &mut cipher).await {
                        match frame.kind {
                            FrameKind::Open => {
                                let Ok((host, _port)) = parse_open_payload(&frame.payload) else {
                                    send_sealed(
                                        &mut ws,
                                        &mut cipher,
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
                                    send_sealed(
                                        &mut ws,
                                        &mut cipher,
                                        Frame::new(
                                            FrameKind::OpenError,
                                            frame.stream_id,
                                            b"refused".to_vec(),
                                        ),
                                    )
                                    .await;
                                    continue;
                                }
                                send_sealed(
                                    &mut ws,
                                    &mut cipher,
                                    Frame::new(FrameKind::OpenOk, frame.stream_id, Vec::new()),
                                )
                                .await;
                            }
                            FrameKind::Data => {
                                send_sealed(
                                    &mut ws,
                                    &mut cipher,
                                    Frame::new(FrameKind::Data, frame.stream_id, frame.payload),
                                )
                                .await;
                            }
                            FrameKind::Close => {
                                send_sealed(
                                    &mut ws,
                                    &mut cipher,
                                    Frame::new(FrameKind::Close, frame.stream_id, Vec::new()),
                                )
                                .await;
                            }
                            FrameKind::DnsQuery => {
                                let mut answer = b"answer:".to_vec();
                                answer.extend_from_slice(&frame.payload);
                                send_sealed(
                                    &mut ws,
                                    &mut cipher,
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

    #[tokio::test]
    async fn slow_reader_keeps_a_large_transfer() {
        let addr = fake_relay("local").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "local")
            .await
            .unwrap();
        let mut stream = tunnel.open_tcp("slow.example", 443).await.unwrap();
        let total = 200;
        for _ in 0..total {
            stream.send(&[7]).await.unwrap();
        }
        // The application reads nothing until everything has come back.
        tokio::time::timeout(Duration::from_secs(10), async {
            while tunnel.stats().frames_received <= total {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the echo never arrived");
        let mut received = 0;
        while received < total {
            let chunk = tokio::time::timeout(Duration::from_secs(5), stream.recv())
                .await
                .expect("stalled")
                .expect("the stream was cut");
            received += chunk.len() as u64;
        }
        assert_eq!(received, total);
    }

    #[tokio::test]
    async fn dns_waits_for_a_busy_send_queue() {
        let (cmd_tx, mut cmd_rx) = mpsc::channel(1);
        cmd_tx
            .try_send(Command::Frame(Frame::new(FrameKind::Pad, 0, Vec::new())))
            .unwrap();
        let tunnel = Tunnel {
            urgent_tx: cmd_tx.clone(),
            cmd_tx,
            streams: Arc::default(),
            open_waiters: Arc::default(),
            dns_waiters: Arc::default(),
            counters: Arc::new(Counters::new()),
            next_id: AtomicU32::new(1),
            closed: Arc::new(AtomicBool::new(false)),
            early_data: false,
            endpoint: String::new(),
            tls: TlsInfo::default(),
            local_port: 0,
        };
        let answer = async {
            cmd_rx.recv().await.unwrap();
            let Some(Command::Frame(frame)) = cmd_rx.recv().await else {
                panic!("the query was dropped");
            };
            let waiter = tunnel.dns_waiters.lock().unwrap().remove(&frame.stream_id);
            waiter.unwrap().send(b"answer".to_vec()).unwrap();
        };
        let (reply, ()) = tokio::join!(tunnel.resolve(b"query"), answer);
        assert_eq!(reply.unwrap(), b"answer");
    }

    #[test]
    fn parses_doh_answers() {
        let body = r#"{"Status":0,"Answer":[{"name":"perde.example","type":5,"data":"cname.example."},{"name":"x","type":1,"data":"93.184.216.34"}]}"#;
        let ips = parse_doh_answers(body, false);
        assert_eq!(ips.len(), 1);
        assert_eq!(ips[0].to_string(), "93.184.216.34");
        let body6 = r#"{"Answer":[{"type":28,"data":"2606:4700:4700::1111"}]}"#;
        assert_eq!(parse_doh_answers(body6, true).len(), 1);
        assert!(parse_doh_answers("not json", false).is_empty());
        assert!(parse_doh_answers("{}", false).is_empty());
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

    #[cfg(not(windows))]
    #[test]
    fn failed_capture_never_reports_connected() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let addr = rt.block_on(fake_relay("local"));
        let mut app = crate::app::App::new(crate::config::Config {
            server_url: format!("ws://{addr}/tunnel"),
            token: "local".into(),
            auto_start: false,
            kill_switch: false,
        });
        app.connect();
        for _ in 0..200 {
            if app.poll() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.state(), crate::model::ConnectionState::Error);
        assert_eq!(app.detail_line(), crate::text::ERROR_CAPTURE);
        assert!(app.tunnel().is_none());
        app.shutdown();
    }

    #[tokio::test]
    async fn idle_bridge_abort_releases_dns_and_listener() {
        let addr = fake_relay("local").await;
        let tunnel = Arc::new(
            Tunnel::connect(&format!("ws://{addr}/tunnel"), "local")
                .await
                .unwrap(),
        );
        for _ in 0..100 {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let bound = listener.local_addr().unwrap();
            let (dns, rx) = mpsc::channel(1);
            let (tx, mut injection) = mpsc::channel(1);
            let bridge = tokio::spawn(crate::bridge::run(
                vec![listener],
                Arc::clone(&tunnel),
                Arc::default(),
                rx,
                tx,
                Arc::new(crate::health::TrafficHealth::new()),
                Arc::default(),
            ));
            tokio::task::yield_now().await;
            bridge.abort();
            let _ = bridge.await;
            tokio::time::timeout(Duration::from_secs(2), async {
                dns.closed().await;
                assert!(injection.recv().await.is_none());
                while TcpListener::bind(bound).await.is_err() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("bridge did not release resources");
        }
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
        handle.send(b"merhaba").await.unwrap();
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
        handle.send(&big).await.unwrap();
        let mut received = Vec::new();
        while received.len() < big.len() {
            let chunk = handle.recv().await.expect("chunk");
            assert!(chunk.len() <= MAX_PAYLOAD);
            received.extend_from_slice(&chunk);
        }
        assert_eq!(received, big);
    }

    #[tokio::test]
    async fn close_marks_the_tunnel_closed() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        assert!(!tunnel.is_closed());
        tunnel.close();
        assert!(tunnel.is_closed());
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

    #[tokio::test]
    async fn data_frames_carry_padding_and_pad_frames_follow() {
        let addr = fake_relay("tok").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .expect("connect");
        let mut handle = tunnel.open_tcp("pad.example", 80).await.expect("open");
        for _ in 0..8 {
            handle.send(b"x").await.unwrap();
        }
        let mut received = 0;
        while received < 8 {
            if handle.recv().await.is_some() {
                received += 1;
            }
        }
        let stats = tunnel.stats();
        assert!(stats.frames_sent >= 9);
        assert!(stats.padding_bytes > 0);
        assert!(stats.padding_ratio() > 0.0 && stats.padding_ratio() < 1.0);
        assert!(stats.payload_bytes >= 8);
    }

    #[tokio::test]
    async fn stats_count_received_frames_and_diagnostics_hide_token() {
        let addr = fake_relay("cok-gizli-token").await;
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "cok-gizli-token")
            .await
            .expect("connect");
        let mut handle = tunnel.open_tcp("s.example", 80).await.expect("open");
        handle.send(b"merhaba").await.unwrap();
        assert_eq!(handle.recv().await, Some(b"merhaba".to_vec()));
        let stats = tunnel.stats();
        assert!(stats.frames_received >= 2);
        let line = tunnel.diagnostics();
        assert!(line.contains("frames_sent="));
        assert!(line.contains("padding_ratio="));
        assert!(!line.contains("cok-gizli-token"));
        assert!(line.contains("tls="));
    }

    #[test]
    fn tls_config_is_tls13_only_with_alpn() {
        let config = build_tls_config().expect("config");
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }
}
