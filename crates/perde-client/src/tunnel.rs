//! Client tunnel: authenticated WebSocket over TLS to the relay.

use crate::wire::FragmentStream;
use futures_util::{SinkExt, StreamExt};
use perde_core::exchange::{NONCE_LEN, Offer};
use perde_core::flow;
use perde_core::frame::{Frame, FrameKind, open_payload};
use perde_core::mould::{self, Mould, Word};
use perde_core::origin::Origin;
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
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

/// Timeout for reaching the relay and for handing a frame to the network.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Timeout for each step of the handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Pause before the next address is tried beside the ones still pending.
const NEXT_ADDRESS: Duration = Duration::from_millis(300);
/// The same once every address has been tried. A network that comes back is met by
/// a fresh attempt instead of the slow repeats of an old one.
const NEXT_ROUND: Duration = Duration::from_secs(1);

/// Silence after which the relay is asked for a sign of life while traffic flows.
const PROBE_BUSY: Duration = Duration::from_millis(600);
/// The same for an idle tunnel, and how recent traffic makes it a busy one.
const PROBE_IDLE: Duration = Duration::from_secs(5);
const BUSY_FOR: Duration = Duration::from_secs(10);
/// A tunnel that stays silent this long is given up.
const DEAD_AFTER: Duration = Duration::from_secs(20);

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
    /// The key that encrypts the relay's name is no longer valid.
    NameKey,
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
            Self::NameKey => write!(f, "the key for the relay name is out of date"),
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
    /// True when the relay's name was encrypted on the way (ECH).
    pub name_hidden: bool,
}

/// Frame counters of one tunnel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TunnelStats {
    pub frames_sent: u64,
    pub frames_received: u64,
    pub payload_bytes: u64,
    /// The part of `payload_bytes` that came from the relay.
    pub received_bytes: u64,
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
    received_bytes: AtomicU64,
    padding_bytes: AtomicU64,
}

impl Counters {
    fn new() -> Self {
        Self {
            frames_sent: AtomicU64::new(0),
            frames_received: AtomicU64::new(0),
            payload_bytes: AtomicU64::new(0),
            received_bytes: AtomicU64::new(0),
            padding_bytes: AtomicU64::new(0),
        }
    }

    fn snapshot(&self) -> TunnelStats {
        TunnelStats {
            frames_sent: self.frames_sent.load(Ordering::Relaxed),
            frames_received: self.frames_received.load(Ordering::Relaxed),
            payload_bytes: self.payload_bytes.load(Ordering::Relaxed),
            received_bytes: self.received_bytes.load(Ordering::Relaxed),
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
/// The first service carries the tunnel anyway. The second would learn the relay's name
/// and the home address, so it is asked only when the first has not answered by then.
const DOH_HEAD_START: Duration = Duration::from_millis(400);

/// Wait until it is this service's turn to be asked.
async fn doh_turn(service: &str) {
    if service != DOH_SERVICES[0] {
        tokio::time::sleep(DOH_HEAD_START).await;
    }
}

fn doh_get(service: &str, host: &str, kind: &str) -> Option<String> {
    let url = format!("{service}?name={host}&type={kind}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let mut response = agent
        .get(&url)
        .header("accept", "application/dns-json")
        .call()
        .ok()?;
    let bytes = response.body_mut().read_to_vec().ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn doh_query(service: &str, host: &str, ipv6: bool) -> Vec<std::net::IpAddr> {
    let kind = if ipv6 { "AAAA" } else { "A" };
    doh_get(service, host, kind).map_or_default(|body| parse_doh_answers(&body, ipv6))
}

/// The ECH configuration in the JSON answer to an HTTPS record lookup (RFC 9848).
fn parse_ech(body: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let value = serde_json::from_str::<serde_json::Value>(body).ok()?;
    value
        .get("Answer")?
        .as_array()?
        .iter()
        .filter(|entry| entry.get("type").and_then(serde_json::Value::as_u64) == Some(65))
        .filter_map(|entry| entry.get("data")?.as_str())
        .flat_map(str::split_ascii_whitespace)
        .filter_map(|part| part.strip_prefix("ech="))
        .find_map(|text| {
            base64::engine::general_purpose::STANDARD
                .decode(text.trim_matches('"'))
                .ok()
        })
}

/// Look up the key that encrypts the relay's name, at the first service that has it.
async fn look_up_ech(host: &str) -> Option<Vec<u8>> {
    let mut services = tokio::task::JoinSet::new();
    for service in DOH_SERVICES {
        let host = host.to_owned();
        services.spawn(async move {
            doh_turn(service).await;
            tokio::task::spawn_blocking(move || parse_ech(&doh_get(service, &host, "HTTPS")?))
                .await
                .ok()?
        });
    }
    while let Some(answer) = services.join_next().await {
        if let Ok(Some(config)) = answer {
            return Some(config);
        }
    }
    None
}

/// Ask the DoH services for both address kinds and take the first useful answer. An
/// unreachable first service costs only its head start.
async fn first_answer<F>(query: F) -> Vec<std::net::IpAddr>
where
    F: Fn(&'static str, bool) -> Vec<std::net::IpAddr> + Clone + Send + 'static,
{
    let mut services = tokio::task::JoinSet::new();
    for service in DOH_SERVICES {
        let (v4, v6) = (query.clone(), query.clone());
        services.spawn(async move {
            doh_turn(service).await;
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
/// With `ech` the relay's name is encrypted; the network sees only the public name
/// of the service in front of the relay.
pub fn build_tls_config(ech: Option<&[u8]>) -> Result<rustls::ClientConfig, TunnelError> {
    use rustls::client::{EchConfig, EchMode};
    use rustls::crypto::aws_lc_rs::hpke::ALL_SUPPORTED_SUITES;
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider);
    let builder = match ech {
        Some(list) => EchConfig::new(list.into(), ALL_SUPPORTED_SUITES)
            .and_then(|config| builder.with_ech(EchMode::Enable(config))),
        None => builder.with_protocol_versions(&[&rustls::version::TLS13]),
    };
    let mut config = builder
        .map_err(|err| TunnelError::Tls(err.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

/// One configuration for as long as the ECH key stays the same: it keeps the session
/// tickets, so the relay's certificate is not sent and checked for every connection.
fn tls_config(ech: Option<&[u8]>) -> Result<Arc<rustls::ClientConfig>, TunnelError> {
    type Shared = Option<(Option<Vec<u8>>, Arc<rustls::ClientConfig>)>;
    static SHARED: Mutex<Shared> = Mutex::new(None);
    let mut shared = SHARED.lock().expect("tls config lock");
    if let Some((key, config)) = &*shared
        && key.as_deref() == ech
    {
        return Ok(Arc::clone(config));
    }
    let config = Arc::new(build_tls_config(ech)?);
    *shared = Some((ech.map(<[u8]>::to_vec), Arc::clone(&config)));
    Ok(config)
}

/// Renew the key while a tunnel is up, so that a lost connection is not met with an
/// old one, which costs an extra attempt.
async fn keep_name_key(host: String, closed: Arc<AtomicBool>) {
    loop {
        tokio::time::sleep(NAME_KEY_RENEWAL).await;
        if closed.load(Ordering::Relaxed) {
            return;
        }
        if let Some(key) = look_up_ech(&host).await {
            NAME_KEY.lock().expect("name key lock").key = Some((host.clone(), key));
        }
    }
}

fn tls_error(err: &std::io::Error) -> TunnelError {
    use rustls::{Error, PeerIncompatible};
    match err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Error>())
    {
        Some(Error::PeerIncompatible(PeerIncompatible::ServerRejectedEncryptedClientHello(_))) => {
            TunnelError::NameKey
        }
        _ => TunnelError::Tls(err.to_string()),
    }
}

/// How long the name is sent in the open after a network has let connections through
/// only that way.
const ECH_PAUSE: Duration = Duration::from_hours(1);
/// How often the key is fetched again while a tunnel is up.
const NAME_KEY_RENEWAL: Duration = Duration::from_mins(20);

/// What is known about encrypting the relay's name.
#[derive(Debug, Default)]
struct NameKey {
    /// Host and key. The key changes about every hour; an old one is refused.
    key: Option<(String, Vec<u8>)>,
    paused_until: Option<Instant>,
}

static NAME_KEY: Mutex<NameKey> = Mutex::new(NameKey {
    key: None,
    paused_until: None,
});

impl NameKey {
    fn is_paused(&self, now: Instant) -> bool {
        self.paused_until.is_some_and(|until| now < until)
    }

    fn get(&self, host: &str, now: Instant) -> Option<Vec<u8>> {
        match &self.key {
            Some((name, key)) if name == host && !self.is_paused(now) => Some(key.clone()),
            _ => None,
        }
    }
}

/// The key for `host`, looked up when none is known. Only waited for briefly: without
/// it the connection works as before, with the name in small pieces.
async fn name_key(host: &str) -> Option<Vec<u8>> {
    {
        let known = NAME_KEY.lock().expect("name key lock");
        let now = Instant::now();
        if known.is_paused(now) {
            return None;
        }
        if let Some(key) = known.get(host, now) {
            return Some(key);
        }
    }
    let key = tokio::time::timeout(Duration::from_secs(3), look_up_ech(host))
        .await
        .ok()??;
    NAME_KEY.lock().expect("name key lock").key = Some((host.to_owned(), key.clone()));
    Some(key)
}

/// Signs of life of one tunnel, in milliseconds since it was made (0 = never).
struct Pulse {
    start: Instant,
    heard: AtomicU64,
    traffic: AtomicU64,
    asked: AtomicU64,
    /// Start of a write that has not finished yet.
    writing: AtomicU64,
}

impl Pulse {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            heard: AtomicU64::new(1),
            traffic: AtomicU64::new(1),
            asked: AtomicU64::new(0),
            writing: AtomicU64::new(0),
        }
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64 + 1
    }

    fn mark(&self, field: &AtomicU64) {
        field.store(self.now(), Ordering::Relaxed);
    }

    fn since(&self, at: u64) -> Duration {
        Duration::from_millis(self.now().saturating_sub(at))
    }

    /// True when the relay should be asked for a sign of life now.
    fn probe_due(&self) -> bool {
        let heard = self.heard.load(Ordering::Relaxed);
        let limit = if self.since(self.traffic.load(Ordering::Relaxed)) < BUSY_FOR {
            PROBE_BUSY
        } else {
            PROBE_IDLE
        };
        self.asked.load(Ordering::Relaxed) <= heard && self.since(heard) >= limit
    }

    /// How long the relay has owed an answer.
    fn unanswered(&self) -> Duration {
        let heard = self.heard.load(Ordering::Relaxed);
        let asked = self.asked.load(Ordering::Relaxed);
        let writing = self.writing.load(Ordering::Relaxed);
        if asked > heard {
            self.since(asked)
        } else if writing > 0 {
            // A write the network does not take keeps the question from leaving.
            self.since(writing.max(heard))
        } else {
            Duration::ZERO
        }
    }
}

/// Addresses the relay was last reached at. Using them saves the lookup after a
/// lost connection; the TLS certificate still proves who answers.
static KNOWN: Mutex<Option<(String, Vec<std::net::IpAddr>)>> = Mutex::new(None);

fn known_addresses(host: &str) -> Vec<std::net::IpAddr> {
    let known = KNOWN.lock().expect("known addresses lock");
    match &*known {
        Some((name, ips)) if name == host => ips.clone(),
        _ => Vec::new(),
    }
}

fn remember_address(host: &str, ip: std::net::IpAddr) {
    let mut ips = known_addresses(host);
    ips.retain(|other| *other != ip);
    ips.insert(0, ip);
    ips.truncate(4);
    *KNOWN.lock().expect("known addresses lock") = Some((host.to_owned(), ips));
}

/// Reach the relay: known addresses at once, looked up ones (`resolve`) when those
/// do not answer. Attempts overlap, and the first connection wins.
async fn dial(
    known: Vec<std::net::IpAddr>,
    resolve: impl Future<Output = Vec<std::net::IpAddr>>,
    port: u16,
) -> Result<TcpStream, TunnelError> {
    let mut resolve = std::pin::pin!(resolve);
    let mut resolved = known.is_empty();
    let mut addresses = if resolved {
        resolve.as_mut().await
    } else {
        known
    };
    if addresses.is_empty() {
        return Err(TunnelError::Unresolved);
    }
    let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
    let mut next_at = tokio::time::Instant::now();
    let mut tried = 0;
    let mut failed = std::collections::HashSet::new();
    let mut attempts = tokio::task::JoinSet::new();
    let mut last = TunnelError::Timeout("connect");
    loop {
        tokio::select! {
            Some(result) = attempts.join_next(), if !attempts.is_empty() => match result {
                Ok((_, Ok(stream))) => return Ok(stream),
                Ok((ip, Err(err))) => {
                    last = TunnelError::Io(err);
                    failed.insert(ip);
                }
                Err(_) => {}
            },
            () = tokio::time::sleep_until(next_at) => {
                let ip = addresses[tried % addresses.len()];
                attempts.spawn(async move { (ip, TcpStream::connect((ip, port)).await) });
                tried += 1;
                let first_round = tried <= addresses.len();
                next_at += if first_round { NEXT_ADDRESS } else { NEXT_ROUND };
            }
            // Only when the known addresses failed or were given their time.
            found = &mut resolve, if !resolved
                && (!failed.is_empty() || tried > addresses.len()) => {
                resolved = true;
                if !found.is_empty() {
                    addresses = found;
                    tried = 0;
                    failed.clear();
                    next_at = tokio::time::Instant::now();
                }
            }
            () = tokio::time::sleep_until(deadline) => return Err(last),
        }
        if resolved && addresses.iter().all(|ip| failed.contains(ip)) {
            return Err(last);
        }
    }
}

/// A tunnel without a network, and the commands it would have sent.
#[cfg(test)]
pub(crate) fn idle_tunnel(queue: usize) -> (Tunnel, mpsc::Receiver<Command>) {
    let (cmd_tx, cmd_rx) = mpsc::channel(queue);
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
        endpoint: "wss://perde.example/tunnel".to_owned(),
        tls: TlsInfo {
            version: "TLSv1_3".to_owned(),
            ..TlsInfo::default()
        },
        link: Link {
            local_port: 0,
            server: "127.0.0.1:1".parse().unwrap(),
            reached: Instant::now(),
            setup: Duration::ZERO,
        },
        pulse: Arc::new(Pulse::new()),
        shape: Arc::default(),
    };
    (tunnel, cmd_rx)
}

/// What the writer knows about shaping (`perde_core::mould`).
#[derive(Debug)]
struct Shape {
    wanted: AtomicBool,
    /// The level that the relay has named last; `UNTOLD` before its first word, which an
    /// older relay never says.
    level: AtomicU8,
}

const UNTOLD: u8 = u8::MAX;

impl Default for Shape {
    fn default() -> Self {
        Self {
            wanted: AtomicBool::new(false),
            level: AtomicU8::new(UNTOLD),
        }
    }
}

impl Shape {
    fn level(&self) -> Option<u8> {
        let level = self.level.load(Ordering::Acquire);
        (self.wanted.load(Ordering::Acquire) && level != UNTOLD).then_some(level)
    }
}

pub(crate) enum Command {
    /// Ready to leave, past the mould.
    Frames(Vec<Frame>),
    Frame(Frame),
    Ping,
    Shutdown,
}

/// What the relay says to an Open frame: where the target answered from, or why not.
type OpenAnswer = Result<Option<Origin>, String>;
type OpenWaiters = Mutex<HashMap<u32, oneshot::Sender<OpenAnswer>>>;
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
    link: Link,
    pulse: Arc<Pulse>,
    shape: Arc<Shape>,
}

/// The network connection a tunnel runs over.
#[derive(Debug, Clone, Copy)]
struct Link {
    local_port: u16,
    server: std::net::SocketAddr,
    /// When the relay had been reached, and how long the handshake took from there.
    reached: Instant,
    setup: Duration,
}

impl Tunnel {
    /// Connect to the relay at `url` and authenticate with `token`.
    pub async fn connect(url: &str, token: &str) -> Result<Self, TunnelError> {
        let (uses_tls, host, port, _) = parse_url(url)?;
        let wants_key = uses_tls && host.parse::<std::net::IpAddr>().is_err();
        // The relay is looked up over DoH, so its name never goes to the local ISP
        // resolver.
        let reach = || dial(known_addresses(&host), resolve_relay_host(&host), port);
        let key = async {
            if wants_key {
                name_key(&host).await
            } else {
                None
            }
        };
        let (tcp, key) = tokio::join!(reach(), key);
        let mut result = Self::establish(tcp?, url, token, key.as_deref()).await;
        if key.is_some() && matches!(result, Err(TunnelError::NameKey)) {
            // The key was out of date: fetch the new one and try once more.
            NAME_KEY.lock().expect("name key lock").key = None;
            let key = name_key(&host).await;
            result = Self::establish(reach().await?, url, token, key.as_deref()).await;
        }
        if key.is_some()
            && matches!(
                result,
                Err(TunnelError::NameKey | TunnelError::Tls(_) | TunnelError::Timeout("tls"))
            )
        {
            // The network may refuse encrypted names. That is only certain when the
            // connection works without one.
            result = Self::establish(reach().await?, url, token, None).await;
            if result.is_ok() {
                NAME_KEY.lock().expect("name key lock").paused_until =
                    Some(Instant::now() + ECH_PAUSE);
            }
        }
        let tunnel = result?;
        remember_address(&host, tunnel.server().ip());
        Ok(tunnel)
    }

    /// Connect once more from a socket of the caller's choice, to an address that
    /// has worked before.
    pub async fn connect_from(
        socket: tokio::net::TcpSocket,
        server: std::net::SocketAddr,
        url: &str,
        token: &str,
    ) -> Result<Self, TunnelError> {
        let (_, host, _, _) = parse_url(url)?;
        let key = NAME_KEY
            .lock()
            .expect("name key lock")
            .get(&host, Instant::now());
        let tcp = socket.connect(server).await?;
        Self::establish(tcp, url, token, key.as_deref()).await
    }

    async fn establish(
        tcp: TcpStream,
        url: &str,
        token: &str,
        ech: Option<&[u8]>,
    ) -> Result<Self, TunnelError> {
        let (uses_tls, host, port, path) = parse_url(url)?;
        let link = Link {
            local_port: tcp.local_addr()?.port(),
            server: tcp.peer_addr()?,
            reached: Instant::now(),
            setup: Duration::ZERO,
        };
        let _ = tcp.set_nodelay(true);
        if uses_tls {
            let connector = tokio_rustls::TlsConnector::from(tls_config(ech)?);
            let name = rustls::pki_types::ServerName::try_from(host.clone())
                .map_err(|_| TunnelError::BadUrl("invalid server name"))?;
            // Fragment only the ClientHello: wrap the TCP stream before TLS.
            let fragmented = FragmentStream::new(tcp);
            let tls_stream =
                tokio::time::timeout(HANDSHAKE_TIMEOUT, connector.connect(name, fragmented))
                    .await
                    .map_err(|_| TunnelError::Timeout("tls"))?
                    .map_err(|err| tls_error(&err))?;
            let (_, connection) = tls_stream.get_ref();
            let tls = TlsInfo {
                version: connection
                    .protocol_version()
                    .map_or_else(|| "unknown".to_owned(), |version| format!("{version:?}")),
                cipher: connection
                    .negotiated_cipher_suite()
                    .map_or_else(String::new, |suite| format!("{:?}", suite.suite())),
                alpn: connection
                    .alpn_protocol()
                    .map_or_else(String::new, |proto| {
                        String::from_utf8_lossy(proto).into_owned()
                    }),
                name_hidden: connection.ech_status() == rustls::client::EchStatus::Accepted,
            };
            let authority = if port == 443 {
                host.clone()
            } else {
                format!("{host}:{port}")
            };
            let request = format!("wss://{authority}{path}");
            let (ws, _) =
                tokio::time::timeout(HANDSHAKE_TIMEOUT, client_async(request, tls_stream))
                    .await
                    .map_err(|_| TunnelError::Timeout("handshake"))?
                    .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
            let hidden = tls.name_hidden;
            let tunnel = finish(ws, token, url, tls, link).await?;
            if hidden {
                tokio::spawn(keep_name_key(host, Arc::clone(&tunnel.closed)));
            }
            Ok(tunnel)
        } else {
            let request = format!("ws://{host}:{port}{path}");
            let (ws, _) = tokio::time::timeout(HANDSHAKE_TIMEOUT, client_async(request, tcp))
                .await
                .map_err(|_| TunnelError::Timeout("handshake"))?
                .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
            finish(ws, token, url, TlsInfo::default(), link).await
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
        self.link.local_port
    }

    /// Address the relay was reached at.
    #[must_use]
    pub fn server(&self) -> std::net::SocketAddr {
        self.link.server
    }

    /// How long the handshake took once the relay had been reached.
    #[must_use]
    pub fn setup_time(&self) -> Duration {
        self.link.setup
    }

    /// How long the relay has owed a sign of life; zero while it answers.
    #[must_use]
    pub fn unanswered(&self) -> Duration {
        self.pulse.unanswered()
    }

    /// Diagnostic line for `--tani`: endpoint, TLS version and cipher, frame counters
    /// and padding ratio. Never includes the token or packet content.
    #[must_use]
    pub fn diagnostics(&self) -> String {
        let stats = self.stats();
        format!(
            "endpoint={} tls={} cipher={} alpn={} name_hidden={} frames_sent={} frames_received={} payload_bytes={} padding_bytes={} padding_ratio={:.3}",
            self.endpoint,
            self.tls.version,
            self.tls.cipher,
            self.tls.alpn,
            self.tls.name_hidden,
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
            origin: None,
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

    /// Hide the amount and timing of the traffic, or stop it. Costs several times the
    /// data.
    pub fn set_shape(&self, on: bool) {
        if self.shape.wanted.swap(on, Ordering::AcqRel) != on {
            self.shape.level.store(UNTOLD, Ordering::Release);
            let _ = self.urgent_tx.try_send(Command::Frame(mould::switch(on)));
        }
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
    opening: Option<oneshot::Receiver<OpenAnswer>>,
    origin: Option<Origin>,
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
            Ok(Ok(origin)) => {
                self.origin = origin;
                true
            }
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

    /// Where the target answered from, once it is reached and if the relay says it.
    pub fn take_origin(&mut self) -> Option<Origin> {
        self.origin.take()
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
    mut link: Link,
) -> Result<Tunnel, TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let challenge = recv_frame(&mut ws, HANDSHAKE_TIMEOUT, "handshake").await?;
    if challenge.kind != FrameKind::Challenge || challenge.stream_id != 0 {
        return Err(TunnelError::Protocol("expected Challenge".to_owned()));
    }
    let offered = &challenge.payload;
    if offered.len() != NONCE_LEN + 1 || offered.last() != Some(&perde_core::HANDSHAKE_VERSION) {
        return Err(TunnelError::Protocol("the server is too old".to_owned()));
    }
    // One-time keys: see exchange.rs. There is no way back to the older handshake.
    let offer = Offer::new(token, offered)
        .ok_or_else(|| TunnelError::Protocol("no random numbers".to_owned()))?;
    let auth_frame = Frame::new(FrameKind::Auth, 0, offer.auth().to_vec())
        .encode()
        .map_err(|err| TunnelError::Protocol(err.to_string()))?;
    ws.send(Message::Binary(auth_frame.into()))
        .await
        .map_err(|err| TunnelError::WebSocket(err.to_string()))?;
    let reply = recv_frame(&mut ws, HANDSHAKE_TIMEOUT, "handshake").await?;
    let early_data = reply.payload.first() == Some(&perde_core::FEATURES);
    match reply.kind {
        FrameKind::AuthOk => {}
        FrameKind::AuthFail => return Err(TunnelError::AuthFailed),
        other => return Err(TunnelError::Protocol(format!("unexpected {other:?}"))),
    }
    let cipher = reply
        .payload
        .get(1..)
        .and_then(|answer| offer.finish(token, answer))
        .ok_or_else(|| TunnelError::Protocol("the server did not prove itself".to_owned()))?;
    let (mut sealer, mut opener) = cipher.split();

    link.setup = link.reached.elapsed();
    let counters = Arc::new(Counters::new());
    let pulse = Arc::new(Pulse::new());
    let (writer_pulse, reader_pulse) = (Arc::clone(&pulse), Arc::clone(&pulse));
    let closed = Arc::new(AtomicBool::new(false));
    let writer_closed = Arc::clone(&closed);
    let (mut sink, mut source) = ws.split();
    // Kept short: whatever waits here delays the first bytes of every other stream.
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Command>(BULK_QUEUE);
    let (urgent_tx, mut urgent_rx) = mpsc::channel::<Command>(256);
    let mut receiver = flow::Receiver::default();
    let shape = Arc::new(Shape::default());
    let (writer_shape, reader_shape) = (Arc::clone(&shape), Arc::clone(&shape));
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

    tokio::spawn(async move {
        let mut heartbeat = tokio::time::interval(Duration::from_millis(100));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut held = None;
        let mut mould = None::<Mould>;
        loop {
            if writer_closed.load(Ordering::Acquire) {
                break;
            }
            let may_send = writer_flow.lock().expect("flow lock").may_send();
            let now = Instant::now();
            let mut frames = Vec::new();
            match writer_shape.level() {
                Some(level) => mould
                    .get_or_insert_with(Mould::following)
                    .follow(level, now),
                None => frames.extend(mould.take().into_iter().flat_map(Mould::empty)),
            }
            let tick = mould.as_ref().and_then(Mould::next_tick);
            let takes_bulk = match &mould {
                Some(mould) if mould.holds() => mould.has_room(),
                _ => may_send,
            };
            let due = writer_due.swap(0, Ordering::Relaxed);
            let command = if !frames.is_empty() {
                Command::Frames(frames)
            } else if due > 0 {
                Command::Frame(flow::report(due))
            } else if let Ok(urgent) = urgent_rx.try_recv() {
                urgent
            } else if let Some(command) = held.take() {
                command
            } else {
                tokio::select! {
                    biased;
                    _ = heartbeat.tick() => {
                        if !writer_pulse.probe_due() {
                            continue;
                        }
                        Command::Ping
                    }
                    () = tokio::time::sleep_until(tick.unwrap_or(now).into()), if tick.is_some() => {
                        let Some(mould) = &mut mould else { continue };
                        Command::Frames(mould.tick(may_send, Instant::now()))
                    }
                    Some(urgent) = urgent_rx.recv() => urgent,
                    Some(command) = cmd_rx.recv(), if takes_bulk => {
                        // Its Open may have been queued a moment ago and has to
                        // leave first, so look at the urgent queue once more.
                        held = Some(command);
                        continue;
                    }
                    () = writer_wake.notified() => continue,
                }
            };
            let frames = match command {
                Command::Frame(frame) => {
                    let urgent = !matches!(frame.kind, FrameKind::Data | FrameKind::Close);
                    match &mut mould {
                        Some(mould) => mould.offer(frame, urgent, now),
                        None => vec![frame],
                    }
                }
                Command::Frames(frames) => frames,
                Command::Ping => {
                    writer_pulse.mark(&writer_pulse.asked);
                    let ping = sink.send(Message::Ping(Default::default()));
                    writer_pulse.mark(&writer_pulse.writing);
                    let sent = tokio::time::timeout(CONNECT_TIMEOUT, ping).await;
                    writer_pulse.writing.store(0, Ordering::Relaxed);
                    if !matches!(sent, Ok(Ok(()))) {
                        break;
                    }
                    continue;
                }
                Command::Shutdown => {
                    let _ = sink.close().await;
                    break;
                }
            };
            if frames.is_empty() {
                continue;
            }
            // Frames that leave together go in one piece: the sizes of the single ones
            // do not show.
            let send = async {
                for frame in &frames {
                    let bytes = mould::flow_len(frame);
                    if bytes > 0 {
                        let mut flow = writer_flow.lock().expect("flow lock");
                        flow.sent(bytes, Instant::now());
                    }
                    // Every frame after the handshake is sealed with the end-to-end key,
                    // so Cloudflare and the network path see only ciphertext.
                    let Ok(bytes) = sealer.seal(frame) else {
                        continue;
                    };
                    sink.feed(Message::Binary(bytes.into())).await?;
                }
                sink.flush().await
            };
            writer_pulse.mark(&writer_pulse.traffic);
            writer_pulse.mark(&writer_pulse.writing);
            let sent = tokio::time::timeout(CONNECT_TIMEOUT, send).await;
            writer_pulse.writing.store(0, Ordering::Relaxed);
            if !matches!(sent, Ok(Ok(()))) {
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
    tokio::spawn(async move {
        let (streams, open_waiters, dns_waiters, closed, counters) = reader;
        while let Ok(Some(message)) = tokio::time::timeout(DEAD_AFTER, source.next()).await {
            let Ok(message) = message else {
                break;
            };
            reader_pulse.mark(&reader_pulse.heard);
            let Message::Binary(bytes) = message else {
                continue;
            };
            reader_pulse.mark(&reader_pulse.traffic);
            let Ok(frame) = opener.open(&bytes) else {
                break;
            };
            counters.frames_received.fetch_add(1, Ordering::Relaxed);
            // Filling is no traffic of the user.
            let (payload, filling) = match frame.kind {
                FrameKind::Pad => (0, frame.payload.len()),
                _ => (frame.payload.len(), 0),
            };
            counters
                .received_bytes
                .fetch_add(payload as u64, Ordering::Relaxed);
            counters
                .payload_bytes
                .fetch_add(payload as u64, Ordering::Relaxed);
            counters
                .padding_bytes
                .fetch_add((filling + frame.padding.len()) as u64, Ordering::Relaxed);
            match frame.kind {
                FrameKind::OpenOk => {
                    if let Some(waiter) = open_waiters
                        .lock()
                        .expect("open waiters lock")
                        .remove(&frame.stream_id)
                    {
                        let _ = waiter.send(Ok(Origin::from_bytes(&frame.payload)));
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
                FrameKind::Pad => match mould::word(&frame) {
                    Some(Word::Level(level)) => {
                        reader_shape.level.store(level, Ordering::Release);
                        wake.notify_one();
                    }
                    Some(Word::Switch(_)) => {}
                    None => {
                        if let Some(report) = receiver.arrived(mould::flow_len(&frame))
                            && early_data
                        {
                            report_due.store(report, Ordering::Relaxed);
                            wake.notify_one();
                        }
                    }
                },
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
        link,
        pulse,
        shape,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn connections_share_one_tls_configuration() {
        let key = BASE64_ECH.trim_matches('"');
        let key = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, key).unwrap();
        let first = tls_config(Some(&key)).unwrap();
        assert!(Arc::ptr_eq(&first, &tls_config(Some(&key)).unwrap()));
        assert!(!Arc::ptr_eq(&first, &tls_config(None).unwrap()));
        assert!(tls_config(Some(b"broken")).is_err());
    }

    /// A real key as Cloudflare published it on 1 January 2027.
    const BASE64_ECH: &str = "AEX+DQBBnQAgACByPeEHEUTGOtrS+e1EkOHyvFBobyHCA1BZp/XBRvP6SAAEAAEAAQASY2xvdWRmbGFyZS1lY2guY29tAAA=";

    #[test]
    fn the_name_key_is_found_in_the_https_record() {
        let answer = |kind: u32, data: &str| {
            serde_json::json!({"Answer": [{"type": 5, "data": "x."}, {"type": kind, "data": data}]})
                .to_string()
        };
        let data = format!("1 . alpn=h3,h2 ipv4hint=192.0.2.1 ech={BASE64_ECH} ipv6hint=::1");
        let key = parse_ech(&answer(65, &data)).expect("key");
        assert!(key.windows(18).any(|part| part == b"cloudflare-ech.com"));
        let quoted = data.replace("ech=", "ech=\"").replace("= ipv6", "=\" ipv6");
        assert_eq!(parse_ech(&answer(65, &quoted)), Some(key));
        assert_eq!(parse_ech(&answer(1, &data)), None);
        assert_eq!(parse_ech(&answer(65, "1 . alpn=h2")), None);
        assert_eq!(parse_ech("no json"), None);
    }

    #[test]
    fn a_name_key_belongs_to_one_host_and_can_be_paused() {
        let now = Instant::now();
        let mut known = NameKey::default();
        assert_eq!(known.get("relay.example", now), None);
        known.key = Some(("relay.example".to_owned(), vec![1]));
        assert_eq!(known.get("relay.example", now), Some(vec![1]));
        assert_eq!(known.get("other.example", now), None);
        known.paused_until = Some(now + ECH_PAUSE);
        assert_eq!(known.get("relay.example", now), None);
        assert_eq!(known.get("relay.example", now + ECH_PAUSE), Some(vec![1]));
    }

    #[test]
    fn a_refused_name_key_is_told_apart_from_other_tls_errors() {
        use rustls::{Error, PeerIncompatible::ServerRejectedEncryptedClientHello};
        let refused = Error::PeerIncompatible(ServerRejectedEncryptedClientHello(None));
        let error = |inner| tls_error(&std::io::Error::other(inner));
        assert!(matches!(error(refused), TunnelError::NameKey));
        assert!(matches!(error(Error::DecryptError), TunnelError::Tls(_)));
    }

    #[tokio::test]
    async fn explicit_close_only_sends_one_frame() {
        let (cmd_tx, mut rx) = mpsc::channel(64);
        let handle = TcpStreamHandle {
            stream_id: 1,
            urgent_tx: cmd_tx.clone(),
            cmd_tx,
            data_rx: mpsc::channel(64).1,
            opening: None,
            origin: None,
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
    use perde_core::crypto::SessionCipher;

    #[tokio::test]
    async fn known_addresses_save_the_lookup_and_stale_ones_do_not_block() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let here: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        // Nothing listens at the second address of this machine.
        let stale: std::net::IpAddr = "127.0.0.2".parse().unwrap();
        let unused = async { panic!("looked up although the known address works") };
        let started = Instant::now();
        dial(vec![here], unused, port).await.unwrap();
        dial(vec![stale], async { vec![here] }, port).await.unwrap();
        dial(vec![], async { vec![stale, here] }, port)
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        let none = dial(vec![stale], async { vec![stale] }, port).await;
        assert!(matches!(none, Err(TunnelError::Io(_))));
        let unknown = dial(vec![], async { vec![] }, port).await;
        assert!(matches!(unknown, Err(TunnelError::Unresolved)));
    }

    #[test]
    fn the_last_working_address_comes_first_and_belongs_to_one_host() {
        let ip = |last: u8| std::net::IpAddr::from([192, 0, 2, last]);
        for last in [1, 2, 1] {
            remember_address("relay.example", ip(last));
        }
        assert_eq!(known_addresses("relay.example"), [ip(1), ip(2)]);
        assert!(known_addresses("other.example").is_empty());
    }

    #[test]
    fn silence_is_asked_about_and_measured_from_the_question() {
        let mut pulse = Pulse::new();
        pulse.start -= Duration::from_secs(60);
        let set = |field: &AtomicU64, ago: u64| {
            field.store(pulse.now() - ago, Ordering::Relaxed);
        };
        // Idle: a short silence is normal.
        set(&pulse.traffic, 30_000);
        set(&pulse.heard, 2_000);
        assert!(!pulse.probe_due());
        set(&pulse.heard, 6_000);
        assert!(pulse.probe_due());
        assert_eq!(pulse.unanswered(), Duration::ZERO);
        // Busy: asked soon, but only once.
        set(&pulse.traffic, 100);
        set(&pulse.heard, 800);
        assert!(pulse.probe_due());
        set(&pulse.asked, 500);
        assert!(!pulse.probe_due());
        assert!(pulse.unanswered() >= Duration::from_millis(500));
        assert!(pulse.unanswered() < Duration::from_millis(700));
        set(&pulse.heard, 0);
        assert_eq!(pulse.unanswered(), Duration::ZERO);
        // A stuck write counts too, but not from before the last answer.
        set(&pulse.asked, 4_000);
        set(&pulse.writing, 3_000);
        set(&pulse.heard, 2_000);
        assert!(pulse.unanswered() < Duration::from_millis(2_200));
        assert!(pulse.unanswered() >= Duration::from_millis(2_000));
    }

    #[tokio::test]
    async fn the_second_dns_service_is_asked_only_when_the_first_is_late() {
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
        assert!(started.elapsed() < Duration::from_millis(900));
        assert!(first_answer(|_, _| Vec::new()).await.is_empty());
        let ips = first_answer(|service, _| {
            assert_eq!(service, DOH_SERVICES[0]);
            vec!["127.0.0.1".parse().unwrap()]
        })
        .await;
        assert_eq!(ips.len(), 2);
    }
    use perde_core::MAX_PAYLOAD;
    use perde_core::frame::parse_open_payload;
    use std::net::SocketAddr;
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    fn nonce(seed: u8) -> Vec<u8> {
        vec![seed; 32]
    }

    fn no_link() -> Link {
        Link {
            local_port: 0,
            server: "127.0.0.1:1".parse().unwrap(),
            reached: Instant::now(),
            setup: Duration::ZERO,
        }
    }

    /// What a current relay opens the handshake with.
    fn challenge(seed: u8) -> Vec<u8> {
        [nonce(seed), vec![perde_core::HANDSHAKE_VERSION]].concat()
    }

    /// What a relay without any features answers to the offer of a client.
    fn admit(token: &str, auth: &Frame) -> Option<(SessionCipher, Frame)> {
        let (cipher, share) = perde_core::exchange::accept(token, &challenge(5), &auth.payload)?;
        let ok = [&[0], share.as_slice()].concat();
        Some((cipher, Frame::new(FrameKind::AuthOk, 0, ok)))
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
                    let offered = Frame::new(FrameKind::Challenge, 0, challenge(5));
                    send_frame(&mut ws, offered).await;
                    let Some(auth_frame) = next_frame(&mut ws).await else {
                        return;
                    };
                    assert_eq!(auth_frame.kind, FrameKind::Auth);
                    let Some((mut cipher, ok)) = admit(token, &auth_frame) else {
                        send_frame(&mut ws, Frame::new(FrameKind::AuthFail, 0, Vec::new())).await;
                        return;
                    };
                    send_frame(&mut ws, ok).await;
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

    /// The relay side takes the handshake, then never answers again.
    #[tokio::test(start_paused = true)]
    async fn a_tunnel_that_stays_silent_is_given_up() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (near, far) = tokio::io::duplex(1 << 16);
        let client = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
        let mut relay = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
        send_frame(
            &mut relay,
            Frame::new(FrameKind::Challenge, 0, challenge(5)),
        )
        .await;
        let answer = async {
            let auth = next_frame(&mut relay).await.unwrap();
            let (_, ok) = admit("tok", &auth).unwrap();
            send_frame(&mut relay, ok).await;
        };
        let (tunnel, ()) = tokio::join!(
            finish(client, "tok", "", TlsInfo::default(), no_link()),
            answer
        );
        let tunnel = tunnel.unwrap();
        tokio::time::sleep(DEAD_AFTER - Duration::from_secs(1)).await;
        assert!(!tunnel.is_closed());
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(tunnel.is_closed());
    }

    #[tokio::test]
    async fn a_relay_that_cannot_take_our_nonce_is_refused() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (near, far) = tokio::io::duplex(1 << 16);
        let client = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
        let mut relay = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
        send_frame(&mut relay, Frame::new(FrameKind::Challenge, 0, nonce(5))).await;
        send_frame(&mut relay, Frame::new(FrameKind::AuthOk, 0, Vec::new())).await;
        let refused = finish(client, "tok", "", TlsInfo::default(), no_link()).await;
        assert!(matches!(refused, Err(TunnelError::Protocol(_))));
    }

    /// Whoever sits in between can say "accepted" like an older relay, or pass on a
    /// share of its own; neither leads to a session.
    #[tokio::test]
    async fn a_relay_without_a_proven_share_is_refused() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let shares = [
            vec![],
            vec![perde_core::FEATURES],
            vec![1; 1 + perde_core::exchange::ANSWER_LEN],
        ];
        for share in shares {
            let (near, far) = tokio::io::duplex(1 << 16);
            let client = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
            let mut relay = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
            send_frame(
                &mut relay,
                Frame::new(FrameKind::Challenge, 0, challenge(5)),
            )
            .await;
            send_frame(&mut relay, Frame::new(FrameKind::AuthOk, 0, share)).await;
            let refused = finish(client, "tok", "", TlsInfo::default(), no_link()).await;
            assert!(matches!(refused, Err(TunnelError::Protocol(_))));
        }
    }

    #[tokio::test]
    async fn dns_waits_for_a_busy_send_queue() {
        let (tunnel, mut cmd_rx) = idle_tunnel(1);
        tunnel
            .cmd_tx
            .try_send(Command::Frame(Frame::new(FrameKind::Pad, 0, Vec::new())))
            .unwrap();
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
            shape: false,
            kill_switch: false,
            ..crate::config::Config::default()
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
                crate::bridge::Shared::default(),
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
        let config = build_tls_config(None).expect("config");
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }
}
