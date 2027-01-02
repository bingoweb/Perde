//! Local bridge: accepts TCP connections rewritten by the capture layer, pipes them
//! through the tunnel, and answers DNS requests.

use crate::health::TrafficHealth;
use crate::sides::{Inside, question_name};
use crate::tunnel::{OPEN_TIMEOUT, TcpStreamHandle, Tunnel};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// A destination an application wanted to reach before the capture layer rewrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Target {
    pub ip: IpAddr,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Flow {
    source: SocketAddr,
    target: Target,
}

/// How long a rewritten connection may take to arrive at the bridge.
const ARRIVAL: Duration = Duration::from_secs(30);
/// How long a finished connection stays known. Its last data and its end are still
/// on their way back to the application, perhaps more than once, and only a known
/// connection gets its original address back.
const LINGER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy)]
enum Stage {
    Expected(Instant),
    Active,
    Finished(Instant),
}

impl Stage {
    fn is_over(self, now: Instant) -> bool {
        match self {
            Self::Expected(since) => now.saturating_duration_since(since) >= ARRIVAL,
            Self::Active => false,
            Self::Finished(since) => now.saturating_duration_since(since) >= LINGER,
        }
    }
}

#[derive(Debug, Default)]
struct Routes {
    by_port: HashMap<u16, (Flow, Stage)>,
    by_flow: HashMap<Flow, u16>,
    cursor: u16,
}

#[derive(Debug)]
pub struct PortMap {
    bridge_port: u16,
    inner: Mutex<Routes>,
}

impl Default for PortMap {
    fn default() -> Self {
        Self::for_port(DEFAULT_BRIDGE_PORT)
    }
}

impl PortMap {
    pub fn for_port(bridge_port: u16) -> Self {
        Self {
            inner: Mutex::default(),
            bridge_port,
        }
    }

    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn insert(&self, port: u16, target: Target) {
        self.register(SocketAddr::from(([127, 0, 0, 1], port)), target);
    }

    pub fn register(&self, source: SocketAddr, target: Target) -> Option<u16> {
        self.register_at(source, target, Instant::now())
    }

    fn register_at(&self, source: SocketAddr, target: Target, now: Instant) -> Option<u16> {
        let flow = Flow { source, target };
        let mut routes = self.inner.lock().expect("port map");
        if let Some(port) = routes.by_flow.get(&flow) {
            return Some(*port);
        }
        let Routes {
            by_port,
            by_flow,
            cursor,
        } = &mut *routes;
        if by_port.len() >= 1024 {
            by_port.retain(|_, (old, stage)| {
                let keep = !stage.is_over(now);
                if !keep {
                    by_flow.remove(old);
                }
                keep
            });
        }
        let mut port = source.port();
        if let Some((old, stage)) = by_port.get(&port)
            && stage.is_over(now)
        {
            by_flow.remove(old);
            by_port.remove(&port);
        }
        if port == self.bridge_port || by_port.contains_key(&port) {
            port = (0..16384).find_map(|_| {
                *cursor = cursor.wrapping_add(1);
                let candidate = 49152 + (*cursor % 16384);
                (candidate != self.bridge_port && !by_port.contains_key(&candidate))
                    .then_some(candidate)
            })?;
        }
        by_flow.insert(flow, port);
        by_port.insert(port, (flow, Stage::Expected(now)));
        Some(port)
    }

    /// Take over an arriving connection: the port of the program, and its target. A program may use the same port for the
    /// same address again as soon as the connection before has finished.
    fn accept(&self, peer: SocketAddr) -> Option<(u16, Target)> {
        let mut routes = self.inner.lock().expect("port map");
        let (flow, stage) = routes.by_port.get_mut(&peer.port())?;
        if flow.source.ip() != peer.ip() || matches!(stage, Stage::Active) {
            return None;
        }
        *stage = Stage::Active;
        Some((flow.source.port(), flow.target))
    }

    pub fn original(&self, port: u16) -> Option<(u16, Target)> {
        let routes = self.inner.lock().expect("port map");
        let (flow, _) = routes.by_port.get(&port)?;
        Some((flow.source.port(), flow.target))
    }

    #[cfg(test)]
    pub fn get(&self, port: u16) -> Option<Target> {
        Some(self.original(port)?.1)
    }

    /// The bridge has written everything; the packets still have to get through.
    fn finish(&self, port: u16) {
        let mut routes = self.inner.lock().expect("port map");
        if let Some((_, stage)) = routes.by_port.get_mut(&port) {
            *stage = Stage::Finished(Instant::now());
        }
    }

    pub fn len(&self) -> usize {
        self.inner.lock().expect("port map").by_port.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// One DNS query captured from an application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsRequest {
    /// Full original IP packet, used to build the reply.
    pub packet: Vec<u8>,
    /// Raw DNS query bytes.
    pub query: Vec<u8>,
    /// WinDivert interface and subinterface index the query was captured on.
    /// The inbound reply is injected on the same interface; 0 means unknown.
    pub interface: [u32; 2],
}

/// A rewritten packet to inject back into the network stack (inbound direction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Injection {
    pub packet: Vec<u8>,
    /// Interface and subinterface index for the inbound injection.
    pub interface: [u32; 2],
}

/// Channel of packets to inject inbound.
pub type InjectSender = mpsc::Sender<Injection>;

/// TCP port the capture layer rewrites web traffic to.
pub const DEFAULT_BRIDGE_PORT: u16 = 18080;

/// Bind the two address families separately, keeping both sockets reserved.
/// A busy preferred port is recoverable, a missing address family is not.
pub fn bind_listeners(preferred: u16) -> std::io::Result<(u16, Vec<TcpListener>)> {
    use socket2::{Domain, Socket, Type};
    use std::io::{ErrorKind, Result};
    fn pair(port: u16) -> Result<(u16, Vec<TcpListener>)> {
        let v4 = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
        let port = v4.local_addr()?.port();
        let v6 = Socket::new(Domain::IPV6, Type::STREAM, None)?;
        v6.set_only_v6(true)?;
        v6.bind(&SocketAddr::from(([0u16; 8], port)).into())?;
        v6.listen(128)?;
        v4.set_nonblocking(true)?;
        v6.set_nonblocking(true)?;
        Ok((
            port,
            vec![
                TcpListener::from_std(v4)?,
                TcpListener::from_std(v6.into())?,
            ],
        ))
    }
    let mut result = pair(preferred);
    for _ in 0..3 {
        let busy = |e: &std::io::Error| {
            matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::PermissionDenied)
        };
        if !result.as_ref().is_err_and(busy) {
            break;
        }
        result = pair(0);
    }
    result
}

/// Internet checksum (RFC 1071) over consecutive parts; every part but the last has
/// an even length. Runs for every packet, so it reads in place, four bytes a step.
pub(crate) fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u64;
    for part in parts {
        let (words, rest) = part.as_chunks::<4>();
        sum += words
            .iter()
            .map(|word| u64::from(u32::from_be_bytes(*word)))
            .sum::<u64>();
        let mut last = [0; 4];
        last[..rest.len()].copy_from_slice(rest);
        sum += u64::from(u32::from_be_bytes(last));
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Build an inbound IPv4/UDP reply to a captured DNS query: swap addresses and ports,
/// replace the payload with `answer`, and recompute both checksums.
#[must_use]
pub fn build_udp_reply(packet: &[u8], answer: &[u8]) -> Option<Vec<u8>> {
    if packet.len() < 28 {
        return None;
    }
    let version_ihl = packet[0];
    if version_ihl >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(version_ihl & 0x0F) * 4;
    if ihl < 20 || packet.len() < ihl + 8 {
        return None;
    }
    if packet[9] != 17 {
        return None;
    }
    let udp = ihl;
    let source_port = [packet[udp], packet[udp + 1]];
    let dest_port = [packet[udp + 2], packet[udp + 3]];
    let mut src = [0u8; 4];
    let mut dst = [0u8; 4];
    src.copy_from_slice(&packet[12..16]);
    dst.copy_from_slice(&packet[16..20]);

    let udp_len = 8 + answer.len();
    if udp_len > 65_535 || ihl + udp_len > 65_535 {
        return None;
    }
    let total_len = ihl + udp_len;
    let mut out = vec![0u8; total_len];
    out[..ihl].copy_from_slice(&packet[..ihl]);
    out[0] = 0x45 | (packet[0] & 0x0F);
    out[2..4].copy_from_slice(&(total_len as u16).to_be_bytes());
    out[6..8].copy_from_slice(&[0, 0]);
    out[8] = 64;
    out[12..16].copy_from_slice(&dst);
    out[16..20].copy_from_slice(&src);
    let ip_checksum = checksum(&[&out[..ihl]]);
    out[10..12].copy_from_slice(&ip_checksum.to_be_bytes());

    out[udp..udp + 2].copy_from_slice(&dest_port);
    out[udp + 2..udp + 4].copy_from_slice(&source_port);
    out[udp + 4..udp + 6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    out[udp + 6..udp + 8].copy_from_slice(&[0, 0]);
    out[udp + 8..].copy_from_slice(answer);

    let [high, low] = (udp_len as u16).to_be_bytes();
    let mut udp_checksum = checksum(&[&dst, &src, &[0, 17, high, low], &out[udp..]]);
    if udp_checksum == 0 {
        udp_checksum = 0xFFFF;
    }
    out[udp + 6..udp + 8].copy_from_slice(&udp_checksum.to_be_bytes());
    Some(out)
}

/// Build a SERVFAIL reply for a query whose upstream lookup failed, with the
/// same transaction id and question so the client stops waiting at once.
#[must_use]
pub fn servfail_for(query: &[u8]) -> Option<Vec<u8>> {
    if query.len() < 12 {
        return None;
    }
    let mut reply = query.to_vec();
    reply[2] = (reply[2] & 0x01) | 0x80; // QR = response, keep RD
    reply[3] = (reply[3] & 0xF0) | 0x02; // RA = 0, RCODE = SERVFAIL
    Some(reply)
}

/// Rewrite the transaction id and the question of a cached answer so it matches
/// the new query before it is injected as a UDP reply.
#[must_use]
pub fn rebind_answer(query: &[u8], answer: Vec<u8>) -> Vec<u8> {
    if query.len() < 2 || answer.len() < 12 {
        return answer;
    }
    let mut bound = answer;
    bound[0] = query[0];
    bound[1] = query[1];
    if let Some(key) = dns_question_key(query) {
        // Copy the question section from the new query (same key bytes, possibly different case).
        let start = 12;
        let end = start + key.len();
        if end <= bound.len() && end <= query.len() {
            bound[start..end].copy_from_slice(&query[start..end]);
        }
    }
    bound
}

/// The resolver marks a name on its blocklist by "no such name" without the
/// "recursion available" bit. True for such an answer; the bit is put back, because
/// Windows may take its absence for a resolver that does not do its work.
pub fn unmark_blocked(answer: &mut [u8]) -> bool {
    let blocked = answer.len() >= 12 && answer[2] & 0x80 != 0 && answer[3] & 0x8F == 3;
    if blocked {
        answer[3] |= 0x80;
    }
    blocked
}

/// Parse a captured outbound UDP DNS IPv4 packet into a DnsRequest.
#[must_use]
pub fn parse_dns_packet(packet: &[u8]) -> Option<DnsRequest> {
    let ihl = usize::from(packet.first()? & 0x0F) * 4;
    if ihl < 20 || packet.len() < ihl + 8 + 12 {
        return None;
    }
    if packet[9] != 17 {
        return None;
    }
    let udp_len = usize::from(u16::from_be_bytes([packet[ihl + 4], packet[ihl + 5]]));
    if udp_len < 8 + 12 || ihl + udp_len > packet.len() {
        return None;
    }
    let query = packet[ihl + 8..ihl + udp_len].to_vec();
    Some(DnsRequest {
        packet: packet.to_vec(),
        query,
        interface: [0, 0],
    })
}

/// Longest time an answer is kept, whatever its own lifetime says.
const MAX_TTL: u32 = 3600;
/// The same for "there is no such name" (RFC 2308 advises a short time).
const MAX_NEGATIVE_TTL: u32 = 300;
const MAX_ENTRIES: usize = 4096;

#[derive(Debug)]
struct CachedAnswer {
    answer: Vec<u8>,
    since: Instant,
    ttl: Duration,
}

/// DNS answers by query. Lives as long as the program: a new connection to the
/// relay does not make a known name unknown.
#[derive(Debug, Default)]
pub struct DnsCache {
    entries: HashMap<Vec<u8>, CachedAnswer>,
}

/// Everything in a query that may change its answer: all of it except the id and
/// the letter case of the name. None for messages that are not plain queries.
#[must_use]
pub fn dns_cache_key(query: &[u8]) -> Option<Vec<u8>> {
    let question = dns_question_key(query)?;
    // Response, opcode, authoritative and truncated bits; answer and authority counts.
    if query[2] & 0xFE != 0 || query[6..10] != [0; 4] {
        return None;
    }
    let mut key = query[2..].to_vec();
    let name_end = 10 + question.len() - 4;
    key[10..name_end].make_ascii_lowercase();
    Some(key)
}

impl DnsCache {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The site whose name was last answered with each of these addresses. Left out
    /// where different sites share the address: then nobody can tell.
    #[must_use]
    pub fn sites_of(&self, wanted: &HashSet<IpAddr>) -> HashMap<IpAddr, String> {
        let mut found = HashMap::<IpAddr, Option<String>>::new();
        for entry in self.entries.values() {
            let Some(name) = question_name(&entry.answer) else {
                continue;
            };
            let site = crate::sides::site(&name);
            visit_addresses(&entry.answer, |ip| {
                if wanted.contains(&ip) {
                    let known = found.entry(ip).or_insert_with(|| Some(site.to_owned()));
                    if known.as_deref() != Some(site) {
                        *known = None;
                    }
                }
            });
        }
        found
            .into_iter()
            .filter_map(|(ip, site)| Some((ip, site?)))
            .collect()
    }

    /// A cached answer that has not expired, and whether it soon will.
    #[must_use]
    pub fn get(&self, key: &[u8], now: Instant) -> Option<(Vec<u8>, bool)> {
        let entry = self.entries.get(key)?;
        let elapsed = now.saturating_duration_since(entry.since);
        if elapsed >= entry.ttl {
            return None;
        }
        let mut copy = entry.answer.clone();
        visit_ttls(&entry.answer, |pos, original| {
            let remaining = original.saturating_sub(elapsed.as_secs() as u32);
            copy[pos..pos + 4].copy_from_slice(&remaining.to_be_bytes());
        })?;
        Some((copy, elapsed * 4 >= entry.ttl * 3))
    }

    pub fn insert(&mut self, key: Vec<u8>, answer: Vec<u8>, now: Instant) {
        let Some(seconds) = dns_answer_ttl(&answer) else {
            return;
        };
        let same_question = dns_question_key(&answer).is_some_and(|question| {
            key.get(10..10 + question.len())
                .is_some_and(|asked| asked.eq_ignore_ascii_case(&question))
        });
        // Truncated answers and server failures are not worth keeping.
        if seconds == 0 || !same_question || answer[2] & 2 != 0 || !matches!(answer[3] & 15, 0 | 3)
        {
            return;
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.entries
                .retain(|_, entry| now.saturating_duration_since(entry.since) < entry.ttl);
            if self.entries.len() >= MAX_ENTRIES {
                return;
            }
        }
        let ttl = Duration::from_secs(u64::from(seconds));
        self.entries.insert(
            key,
            CachedAnswer {
                answer,
                since: now,
                ttl,
            },
        );
    }
}

/// Extract the question section (bytes after the 12-byte header up to the end of
/// QNAME + QTYPE + QCLASS) as a cache key, or None for malformed packets.
#[must_use]
pub fn dns_question_key(query: &[u8]) -> Option<Vec<u8>> {
    if query.len() < 12 {
        return None;
    }
    let qdcount = u16::from_be_bytes([query[4], query[5]]);
    if qdcount != 1 {
        return None;
    }
    let mut pos = 12usize;
    loop {
        let len = *query.get(pos)? as usize;
        pos += 1;
        if len == 0 {
            break;
        }
        if len > 63 {
            return None;
        }
        pos = pos.checked_add(len)?;
        if pos > query.len() {
            return None;
        }
    }
    let end = pos.checked_add(4)?;
    if end > query.len() {
        return None;
    }
    Some(query[12..end].to_vec())
}

/// Seconds a DNS reply may be kept: the smallest TTL of its records. "No such name"
/// and "no such record" count only with the SOA record that limits them.
#[must_use]
pub fn dns_answer_ttl(answer: &[u8]) -> Option<u32> {
    visit_ttls(answer, |_, _| {})
}

/// Every address in an answer.
fn visit_addresses(answer: &[u8], mut visit: impl FnMut(IpAddr)) {
    visit_ttls(answer, |at, _| {
        // TYPE and CLASS stand before the TTL, the length and the data after it.
        let Some(data) = answer.get(at + 6..) else {
            return;
        };
        match (&answer[at - 4..at - 2], &answer[at + 4..at + 6]) {
            ([0, 1], [0, 4]) => visit(IpAddr::from(*data.first_chunk::<4>().unwrap_or(&[0; 4]))),
            ([0, 28], [0, 16]) => {
                visit(IpAddr::from(*data.first_chunk::<16>().unwrap_or(&[0; 16])));
            }
            _ => {}
        }
    });
}

fn visit_ttls(answer: &[u8], mut visit: impl FnMut(usize, u32)) -> Option<u32> {
    if answer.len() < 12 {
        return None;
    }
    let qdcount = u16::from_be_bytes([answer[4], answer[5]]) as usize;
    let ancount = u16::from_be_bytes([answer[6], answer[7]]) as usize;
    let mut pos = 12usize;
    for _ in 0..qdcount {
        loop {
            let len = *answer.get(pos)? as usize;
            if len & 0xC0 == 0xC0 {
                pos += 2;
                break;
            }
            pos += 1;
            if len == 0 {
                break;
            }
            pos += len;
        }
        pos += 4;
    }
    let mut min_ttl: Option<u32> = None;
    let extra = usize::from(u16::from_be_bytes([answer[8], answer[9]]))
        + usize::from(u16::from_be_bytes([answer[10], answer[11]]));
    let authority = ancount..ancount + usize::from(u16::from_be_bytes([answer[8], answer[9]]));
    let negative = ancount == 0 || answer[3] & 15 == 3;
    let mut limited = false;
    for index in 0..ancount + extra {
        // NAME
        loop {
            let len = *answer.get(pos)? as usize;
            if len & 0xC0 == 0xC0 {
                pos += 2;
                break;
            }
            pos += 1;
            if len == 0 {
                break;
            }
            pos += len;
        }
        // TYPE(2) CLASS(2) TTL(4) RDLENGTH(2) RDATA
        let rtype = u16::from_be_bytes([*answer.get(pos)?, *answer.get(pos + 1)?]);
        let ttl = u32::from_be_bytes([
            *answer.get(pos + 4)?,
            *answer.get(pos + 5)?,
            *answer.get(pos + 6)?,
            *answer.get(pos + 7)?,
        ]);
        let rdlength = u16::from_be_bytes([*answer.get(pos + 8)?, *answer.get(pos + 9)?]) as usize;
        if rtype != 41 {
            visit(pos + 4, ttl);
        }
        pos += 10 + rdlength;
        if pos > answer.len() {
            return None;
        }
        if rtype != 41 {
            min_ttl = Some(min_ttl.map_or(ttl, |current| current.min(ttl)));
        }
        if rtype == 6 && authority.contains(&index) && rdlength >= 20 {
            let minimum = u32::from_be_bytes(answer[pos - 4..pos].try_into().ok()?);
            min_ttl = min_ttl.map(|current| current.min(minimum).min(MAX_NEGATIVE_TTL));
            limited = true;
        }
    }
    if negative && !limited {
        return None;
    }
    min_ttl.map(|ttl| ttl.min(MAX_TTL))
}

/// Build an inbound IPv6/UDP reply to a captured DNS query (same idea as
/// [`build_udp_reply`] for IPv6).
#[must_use]
pub fn build_udp_reply_v6(packet: &[u8], answer: &[u8]) -> Option<Vec<u8>> {
    if packet.len() < 48 || packet[0] >> 4 != 6 || packet[6] != 17 {
        return None;
    }
    let payload_len = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    if payload_len < 8 || 40 + payload_len > packet.len() {
        return None;
    }
    let mut src = [0u8; 16];
    let mut dst = [0u8; 16];
    src.copy_from_slice(&packet[8..24]);
    dst.copy_from_slice(&packet[24..40]);
    let source_port = [packet[40], packet[41]];
    let dest_port = [packet[42], packet[43]];
    let udp_len = 8 + answer.len();
    if udp_len > 65_535 {
        return None;
    }
    let total = 40 + udp_len;
    let mut out = vec![0u8; total];
    out[..40].copy_from_slice(&packet[..40]);
    out[4..6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    out[6] = 17;
    out[7] = 64;
    out[8..24].copy_from_slice(&dst);
    out[24..40].copy_from_slice(&src);
    out[40..42].copy_from_slice(&dest_port);
    out[42..44].copy_from_slice(&source_port);
    out[44..46].copy_from_slice(&(udp_len as u16).to_be_bytes());
    out[46..48].copy_from_slice(&[0, 0]);
    out[48..].copy_from_slice(answer);
    let mut checksum = checksum(&[
        &dst,
        &src,
        &(udp_len as u32).to_be_bytes(),
        &[0, 0, 0, 17],
        &out[40..],
    ]);
    if checksum == 0 {
        checksum = 0xFFFF;
    }
    out[46..48].copy_from_slice(&checksum.to_be_bytes());
    Some(out)
}

/// Parse a captured outbound UDP DNS IPv6 packet into a DnsRequest.
#[must_use]
pub fn parse_dns_packet_v6(packet: &[u8]) -> Option<DnsRequest> {
    if packet.len() < 48 || packet[0] >> 4 != 6 || packet[6] != 17 {
        return None;
    }
    let payload_len = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    if payload_len < 8 + 12 || 40 + payload_len > packet.len() {
        return None;
    }
    let udp_len = usize::from(u16::from_be_bytes([packet[44], packet[45]]));
    if udp_len < 8 + 12 || 40 + udp_len > packet.len() {
        return None;
    }
    Some(DnsRequest {
        packet: packet.to_vec(),
        query: packet[48..40 + udp_len].to_vec(),
        interface: [0, 0],
    })
}

/// What every DNS job of one bridge shares.
struct DnsDesk {
    cache: Arc<Mutex<DnsCache>>,
    /// Queries on their way to the relay, with everyone else who asked the same.
    asked: Mutex<HashMap<Vec<u8>, Vec<DnsRequest>>>,
    tx: InjectSender,
    tunnel: Arc<Tunnel>,
    health: Arc<TrafficHealth>,
}

impl DnsDesk {
    async fn reply(&self, request: &DnsRequest, answer: Vec<u8>) {
        let mut answer = rebind_answer(&request.query, answer);
        if unmark_blocked(&mut answer) {
            self.health.record_blocked();
        }
        if let Some(reply) = dns_injection(request, &answer) {
            let _ = self.tx.send(reply).await;
        }
    }

    async fn answer(&self, request: DnsRequest) {
        let Some(key) = dns_cache_key(&request.query) else {
            let answer = self.ask(&request.query).await;
            if let Some(answer) = answer.or_else(|| servfail_for(&request.query)) {
                self.reply(&request, answer).await;
            }
            return;
        };
        let cached = self
            .cache
            .lock()
            .expect("dns cache")
            .get(&key, Instant::now());
        let query = request.query.clone();
        let mut waiting = vec![request];
        if let Some((answer, expiring)) = cached {
            self.reply(&waiting[0], answer).await;
            if !expiring {
                return;
            }
            // Ask again while the old answer still serves, so nobody waits later.
            waiting.clear();
        }
        {
            let mut asked = self.asked.lock().expect("dns jobs");
            if let Some(others) = asked.get_mut(&key) {
                others.append(&mut waiting);
                return;
            }
            asked.insert(key.clone(), Vec::new());
        }
        let answer = self.ask(&query).await;
        if let Some(answer) = &answer {
            self.cache.lock().expect("dns cache").insert(
                key.clone(),
                answer.clone(),
                Instant::now(),
            );
        }
        let others = self.asked.lock().expect("dns jobs").remove(&key);
        waiting.extend(others.into_iter().flatten());
        for request in waiting {
            if let Some(answer) = answer.clone().or_else(|| servfail_for(&request.query)) {
                self.reply(&request, answer).await;
            }
        }
    }

    async fn ask(&self, query: &[u8]) -> Option<Vec<u8>> {
        let answer = self.tunnel.resolve(query).await.ok();
        if answer.is_some() {
            self.health.record_dns_ok();
        } else {
            self.health.record_dns_error();
        }
        answer
    }
}

/// Build the inbound reply for a captured DNS query, on the query's interface.
#[must_use]
pub fn dns_injection(request: &DnsRequest, answer: &[u8]) -> Option<Injection> {
    let packet = if request.packet.first().is_some_and(|b| b >> 4 == 6) {
        build_udp_reply_v6(&request.packet, answer)
    } else {
        build_udp_reply(&request.packet, answer)
    }?;
    Some(Injection {
        packet,
        interface: request.interface,
    })
}

/// What the bridge tells the rest of the program, and what outlives it.
#[derive(Debug, Clone, Default)]
pub struct Shared {
    pub health: Arc<TrafficHealth>,
    pub cache: Arc<Mutex<DnsCache>>,
    pub inside: Arc<Inside>,
}

/// Run the bridge: accept rewritten TCP connections on the listeners, answer DNS requests.
pub async fn run(
    listeners: Vec<TcpListener>,
    tunnel: Arc<Tunnel>,
    ports: Arc<PortMap>,
    mut dns_rx: mpsc::Receiver<DnsRequest>,
    inject_tx: InjectSender,
    shared: Shared,
) {
    let Shared {
        health,
        cache,
        inside,
    } = shared;
    let desk = Arc::new(DnsDesk {
        cache,
        asked: Mutex::default(),
        tx: inject_tx,
        tunnel: Arc::clone(&tunnel),
        health: Arc::clone(&health),
    });
    let mut set = tokio::task::JoinSet::new();
    set.spawn(async move {
        let mut work = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                result = work.join_next(), if !work.is_empty() => {
                    if result.is_some_and(|r| r.is_err()) { break; }
                }
                req = dns_rx.recv(), if work.len() < 32 => {
                    let Some(request) = req else { break };
                    let desk = Arc::clone(&desk);
                    work.spawn(async move { desk.answer(request).await });
                }
            }
        }
    });
    for listener in listeners {
        let tunnel = Arc::clone(&tunnel);
        let ports = Arc::clone(&ports);
        let inside = Arc::clone(&inside);
        let listener_health = Arc::clone(&health);
        set.spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let accepted = tokio::select! {
                    _=connections.join_next(),if !connections.is_empty()=>continue,
                    result=listener.accept()=>result,
                };
                let Ok((stream, peer)) = accepted else {
                    break;
                };
                let tunnel = Arc::clone(&tunnel);
                let ports = Arc::clone(&ports);
                let inside = Arc::clone(&inside);
                let connection_health = Arc::clone(&listener_health);
                connections.spawn(async move {
                    handle_connection(stream, peer, tunnel, ports, inside, connection_health).await;
                });
            }
        });
    }
    let _ = set.join_next().await;
}

/// Pieces of an application's data sent on before the target has been reached: a
/// first request, not an upload to a target that may not exist.
const EARLY_READS: u32 = 8;

/// What the tunnel has to say about one connection.
enum FromTunnel {
    Opened,
    /// Refused, no answer in time, or the tunnel is gone.
    NotOpened,
    Data(Vec<u8>),
    End,
}

/// Wait for the next event. Can be cancelled and called again.
async fn next_event(handle: &mut TcpStreamHandle, deadline: tokio::time::Instant) -> FromTunnel {
    if !handle.is_open() {
        return match tokio::time::timeout_at(deadline, handle.opened()).await {
            Ok(true) => FromTunnel::Opened,
            _ => FromTunnel::NotOpened,
        };
    }
    handle
        .recv()
        .await
        .map_or(FromTunnel::End, FromTunnel::Data)
}

/// Marks the connection as finished however its handler ends.
struct Finish {
    ports: Arc<PortMap>,
    port: u16,
}

impl Drop for Finish {
    fn drop(&mut self) {
        self.ports.finish(self.port);
    }
}

async fn handle_connection(
    stream: TcpStream,
    peer: SocketAddr,
    tunnel: Arc<Tunnel>,
    ports: Arc<PortMap>,
    inside: Arc<Inside>,
    health: Arc<TrafficHealth>,
) {
    let Some((source, target)) = ports.accept(peer) else {
        return;
    };
    let _finish = Finish {
        ports,
        port: peer.port(),
    };
    let mut follow = inside.follow(target.ip, source);
    let _ = stream.set_nodelay(true);
    let deadline = tokio::time::Instant::now() + OPEN_TIMEOUT;
    let Ok(mut handle) = tunnel.open_early(&target.ip.to_string(), target.port).await else {
        health.record_tcp_error();
        return;
    };
    let (mut reader, mut writer) = stream.into_split();
    let mut buf = vec![0u8; 16_384];
    let mut reading = true;
    let mut early = 0;
    loop {
        // Every event ends the select, so the conditions below are looked at afresh.
        tokio::select! {
            read = reader.read(&mut buf), if reading && (handle.is_open() || early < EARLY_READS) => {
                match read {
                    Ok(0) => {
                        reading = false;
                        handle.finish_writing().await;
                    }
                    Err(_) => break,
                    Ok(read) => {
                        if handle.send(&buf[..read]).await.is_err() {
                            health.record_tcp_error();
                            break;
                        }
                        follow.sent(&buf[..read]);
                        // Before the target is reached this proves nothing yet.
                        if handle.is_open() {
                            health.record_tcp_ok();
                        } else {
                            early += 1;
                        }
                    }
                }
            }
            event = next_event(&mut handle, deadline) => match event {
                FromTunnel::Opened => follow.reached(handle.take_origin()),
                FromTunnel::NotOpened => {
                    health.record_tcp_error();
                    break;
                }
                FromTunnel::Data(chunk) => {
                    if writer.write_all(&chunk).await.is_err() {
                        health.record_tcp_error();
                        break;
                    }
                    follow.received(chunk.len());
                    health.record_tcp_ok();
                }
                FromTunnel::End => break,
            },
        }
    }
    let _ = writer.shutdown().await;
    handle.close().await;
}

/// True when a port belongs to the captured web or DNS scope.
#[must_use]
pub fn is_captured_port(port: u16) -> bool {
    matches!(port, 53 | 80 | 443)
}

/// Loopback address the rewritten traffic goes to.
#[must_use]
pub fn loopback() -> IpAddr {
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dns_query_packet() -> Vec<u8> {
        // IPv4 header (20) + UDP header (8) + 12 bytes of DNS query.
        let mut ip = vec![0u8; 20];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&40u16.to_be_bytes());
        ip[8] = 64;
        ip[9] = 17;
        ip[12..16].copy_from_slice(&[192, 168, 1, 50]);
        ip[16..20].copy_from_slice(&[1, 1, 1, 1]);
        let mut udp = vec![0u8; 8];
        udp[0..2].copy_from_slice(&53000u16.to_be_bytes());
        udp[2..4].copy_from_slice(&53u16.to_be_bytes());
        udp[4..6].copy_from_slice(&20u16.to_be_bytes());
        let query = [0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        let mut packet = ip;
        packet.extend_from_slice(&udp);
        packet.extend_from_slice(&query);
        packet
    }

    /// A name is shown only when it can be no other.
    #[test]
    fn an_address_shared_by_different_sites_has_no_name() {
        let answer = |name: &str, ip: [u8; 4]| {
            let mut answer = vec![0, 1, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
            for label in name.split('.') {
                answer.push(label.len() as u8);
                answer.extend(label.as_bytes());
            }
            answer.extend([0, 0, 1, 0, 1, 0xC0, 12, 0, 1, 0, 1, 0, 0, 1, 0, 0, 4]);
            answer.extend(ip);
            answer
        };
        let mut cache = DnsCache::new();
        for (name, ip) in [
            ("www.one.com", [1, 1, 1, 9]),
            ("img.one.com", [1, 1, 1, 9]),
            ("one.com", [1, 1, 1, 8]),
            ("two.com", [1, 1, 1, 8]),
        ] {
            let answer = answer(name, ip);
            let mut query = answer[..answer.len() - 16].to_vec();
            query[2..8].copy_from_slice(&[1, 0, 0, 1, 0, 0]);
            let key = dns_cache_key(&query).expect("key");
            cache.insert(key, answer, Instant::now());
        }
        let wanted = [[1, 1, 1, 9], [1, 1, 1, 8], [1, 1, 1, 7]].map(IpAddr::from);
        let sites = cache.sites_of(&wanted.into());
        assert_eq!(sites, HashMap::from([(wanted[0], "one.com".to_owned())]));
    }

    #[test]
    fn only_names_on_the_blocklist_count_as_blocked() {
        let header = |flags: [u8; 2]| {
            let mut answer = vec![0u8; 12];
            answer[2..4].copy_from_slice(&flags);
            answer
        };
        let mut blocked = header([0x81, 0x03]);
        assert!(unmark_blocked(&mut blocked));
        assert_eq!(blocked[3], 0x83, "Windows sees an ordinary answer");
        for flags in [[0x81, 0x83], [0x81, 0x80], [0x81, 0x02], [0x01, 0x03]] {
            let mut answer = header(flags);
            assert!(!unmark_blocked(&mut answer));
            assert_eq!(answer, header(flags));
        }
        assert!(!unmark_blocked(&mut [0x81; 4]));
    }

    #[test]
    fn same_port_flows_keep_separate_return_paths() {
        let ports = PortMap::new();
        let src = SocketAddr::from(([10, 0, 0, 1], 50000));
        let a = Target {
            ip: [192, 0, 2, 1].into(),
            port: 443,
        };
        let b = Target {
            ip: [192, 0, 2, 2].into(),
            port: 443,
        };
        let one = ports.register(src, a).unwrap();
        let two = ports.register(src, b).unwrap();
        assert_ne!(one, two);
        assert_eq!(ports.register(src, b), Some(two));
        assert_eq!(ports.original(two), Some((50000, b)));
        assert_eq!(ports.accept(src), Some((src.port(), a)));
        assert!(ports.accept(src).is_none());
        assert_eq!(ports.original(one), Some((50000, a)));
    }

    /// The last data and the end of a connection pass the return path after the
    /// bridge is done with it. Forgetting it at once left programs waiting for an
    /// answer that had already arrived.
    #[test]
    fn a_finished_connection_stays_known_until_its_packets_are_through() {
        let ports = PortMap::new();
        let source = SocketAddr::from(([10, 0, 0, 1], 50000));
        let target = |last| Target {
            ip: [192, 0, 2, last].into(),
            port: 80,
        };
        let start = Instant::now();
        assert_eq!(ports.register_at(source, target(1), start), Some(50000));
        assert_eq!(ports.accept(source), Some((source.port(), target(1))));
        ports.finish(50000);
        assert_eq!(ports.original(50000), Some((50000, target(1))));
        // The same port to the same address again is a new connection.
        assert_eq!(ports.register_at(source, target(1), start), Some(50000));
        assert_eq!(ports.accept(source), Some((source.port(), target(1))));
        assert_eq!(ports.accept(source), None, "in use");
        ports.finish(50000);
        // To another address it gets a port of its own until the old one is over.
        let later = Instant::now() + LINGER;
        let soon = ports.register_at(source, target(2), start).unwrap();
        assert_ne!(soon, 50000);
        assert_eq!(ports.register_at(source, target(3), later), Some(50000));
        assert_eq!(ports.original(50000), Some((50000, target(3))));
    }

    #[test]
    fn connections_that_are_over_make_room() {
        let ports = PortMap::new();
        let start = Instant::now();
        let connect = |port: u16, at| {
            let source = SocketAddr::from(([10, 0, 0, 1], port));
            let ip = [192, 0, 2, 1].into();
            ports.register_at(source, Target { ip, port: 443 }, at)
        };
        for port in 1000..2024 {
            connect(port, start);
        }
        ports.accept(SocketAddr::from(([10, 0, 0, 1], 1000)));
        connect(3000, start + ARRIVAL);
        assert_eq!(ports.len(), 2, "the active and the new one");
    }

    #[test]
    fn checksum_matches_the_definition() {
        let data: Vec<u8> = (0..=255).cycle().take(1467).collect();
        for len in [0, 1, 2, 3, 4, 7, 20, 1460, 1467] {
            let mut sum = 0u32;
            for pair in data[..len].chunks(2) {
                sum += u32::from(pair[0]) << 8 | u32::from(*pair.get(1).unwrap_or(&0));
            }
            while sum >> 16 != 0 {
                sum = (sum & 0xFFFF) + (sum >> 16);
            }
            assert_eq!(checksum(&[&data[..len]]), !(sum as u16), "{len}");
            let (head, tail) = data[..len].split_at(len / 4 * 2);
            assert_eq!(checksum(&[head, tail]), !(sum as u16), "{len} in parts");
        }
    }

    #[test]
    fn fallback_port_is_reserved_for_the_bridge() {
        let map = PortMap::for_port(49153);
        let alias = map
            .register(
                SocketAddr::from(([127, 0, 0, 1], 49153)),
                Target {
                    ip: [192, 0, 2, 1].into(),
                    port: 443,
                },
            )
            .unwrap();
        assert_ne!(alias, 49153);
    }

    #[tokio::test]
    async fn busy_port_falls_back_for_both_address_families() {
        let busy = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
        let blocked = busy.local_addr().unwrap().port();
        let (port, listeners) = bind_listeners(blocked).unwrap();
        assert_ne!(port, blocked);
        assert_eq!(listeners.len(), 2);
        for (listener, ip) in listeners.iter().zip(["127.0.0.1", "::1"]) {
            assert_eq!(listener.local_addr().unwrap().port(), port);
            let _client = TcpStream::connect((ip, port)).await.unwrap();
            let _peer = listener.accept().await.unwrap();
        }
    }

    #[test]
    fn port_map_insert_lookup_remove() {
        let map = PortMap::new();
        assert!(map.is_empty());
        map.insert(
            53000,
            Target {
                ip: [192, 0, 2, 1].into(),
                port: 443,
            },
        );
        assert_eq!(map.len(), 1);
        assert_eq!(
            map.get(53000),
            Some(Target {
                ip: [192, 0, 2, 1].into(),
                port: 443
            })
        );
        assert_eq!(map.get(53001), None);
    }

    #[test]
    fn captured_ports_are_web_and_dns_only() {
        for port in [53u16, 80, 443] {
            assert!(is_captured_port(port));
        }
        for port in [22u16, 25, 8080, 8443, 27015] {
            assert!(!is_captured_port(port));
        }
    }

    #[test]
    fn parses_dns_query_packet() {
        let packet = dns_query_packet();
        let request = parse_dns_packet(&packet).expect("dns packet");
        assert_eq!(
            request.query,
            [0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(request.packet.len(), 40);
    }

    #[test]
    fn dns_reply_keeps_the_capture_interface() {
        let mut request = parse_dns_packet(&dns_query_packet()).expect("dns packet");
        assert_eq!(request.interface, [0, 0]);
        request.interface = [17, 3];
        let answer = [0x12, 0x34, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0];
        let reply = dns_injection(&request, &answer).expect("reply");
        assert_eq!(reply.interface, [17, 3]);
        assert_eq!(
            Some(reply.packet),
            build_udp_reply(&request.packet, &answer)
        );
    }

    #[test]
    fn ignores_non_dns_packets() {
        assert!(parse_dns_packet(&[]).is_none());
        let mut tcp = dns_query_packet();
        tcp[9] = 6;
        assert!(parse_dns_packet(&tcp).is_none());
    }

    #[test]
    fn udp_reply_swaps_addresses_and_ports() {
        let packet = dns_query_packet();
        let answer = [0xAAu8; 16];
        let reply = build_udp_reply(&packet, &answer).expect("reply");
        assert_eq!(reply.len(), 20 + 8 + 16);
        assert_eq!(reply[0], 0x45);
        assert_eq!(u16::from_be_bytes([reply[2], reply[3]]), 44);
        assert_eq!(&reply[12..16], &[1, 1, 1, 1]);
        assert_eq!(&reply[16..20], &[192, 168, 1, 50]);
        assert_eq!(u16::from_be_bytes([reply[20], reply[21]]), 53);
        assert_eq!(u16::from_be_bytes([reply[22], reply[23]]), 53000);
        assert_eq!(u16::from_be_bytes([reply[24], reply[25]]), 24);
        assert_eq!(&reply[28..], &answer);
        assert_eq!(checksum(&[&reply[..20]]), 0);
    }

    #[test]
    fn udp_reply_rejects_non_ipv4_or_non_udp() {
        let packet = dns_query_packet();
        let mut tcp = packet.clone();
        tcp[9] = 6;
        assert!(build_udp_reply(&tcp, b"x").is_none());
        let mut v6 = packet.clone();
        v6[0] = 0x60;
        assert!(build_udp_reply(&v6, b"x").is_none());
        assert!(build_udp_reply(&packet[..20], b"x").is_none());
    }

    #[test]
    fn loopback_is_localhost() {
        assert_eq!(loopback(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn dns_cache_returns_fresh_entries_and_expires() {
        let now = std::time::Instant::now();
        let mut cache = DnsCache::new();
        let query = [
            0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0, 7, b'e', b'x', b'a', b'm', b'p', b'l',
            b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1,
        ];
        let key = dns_cache_key(&query).expect("key");
        let mut answer = vec![0u8; 12];
        answer[5] = 1;
        answer[7] = 1;
        // Echo the question, then an A record whose name points to offset 12, TTL 30.
        answer.extend_from_slice(&query[12..]);
        answer.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 1, 2, 3, 4]);
        assert_eq!(dns_answer_ttl(&answer), Some(30));
        let mut zero = answer.clone();
        zero[query.len() + 6..query.len() + 10].fill(0);
        cache.insert(key.clone(), zero, now);
        assert!(cache.get(&key, now).is_none());
        cache.insert(key.clone(), answer.clone(), now);
        assert_eq!(cache.get(&key, now), Some((answer, false)));
        let hit = cache
            .get(&key, now + std::time::Duration::from_secs(20))
            .unwrap();
        assert_eq!(dns_answer_ttl(&hit.0), Some(10));
        let late = cache.get(&key, now + std::time::Duration::from_secs(23));
        assert!(late.unwrap().1, "due for a refresh");
        assert_eq!(
            cache.get(&key, now + std::time::Duration::from_secs(31)),
            None
        );
    }

    /// A query for `www.a.tr` of `kind`, followed by `rest` (such as an EDNS record).
    fn query_for(name: &[u8; 3], kind: u8, rest: &[u8]) -> Vec<u8> {
        let mut query = vec![
            7,
            7,
            1,
            0,
            0,
            1,
            0,
            0,
            0,
            0,
            0,
            u8::from(!rest.is_empty()),
            3,
        ];
        query.extend_from_slice(name);
        query.extend_from_slice(&[1, b'a', 2, b't', b'r', 0, 0, kind, 0, 1]);
        query.extend_from_slice(rest);
        query
    }

    #[test]
    fn cache_key_separates_what_changes_the_answer() {
        let edns = [0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0];
        let plain = dns_cache_key(&query_for(b"www", 1, &[]));
        assert!(plain.is_some());
        assert_eq!(plain, dns_cache_key(&query_for(b"wWW", 1, &[])));
        assert_ne!(plain, dns_cache_key(&query_for(b"www", 28, &[])));
        assert_ne!(plain, dns_cache_key(&query_for(b"www", 1, &edns)));
        // Type 65 (HTTPS) is the letter A as a byte and must not turn into type 97.
        assert_ne!(
            dns_cache_key(&query_for(b"www", 65, &[])),
            dns_cache_key(&query_for(b"www", 97, &[]))
        );
        let mut response = query_for(b"www", 1, &[]);
        response[2] |= 0x80;
        assert_eq!(dns_cache_key(&response), None);
    }

    #[test]
    fn missing_records_are_kept_only_as_long_as_the_zone_allows() {
        let query = query_for(b"www", 65, &[]);
        let key = dns_cache_key(&query).unwrap();
        let mut empty = query.clone();
        empty[2] = 0x81;
        empty[3] = 0x80;
        assert_eq!(dns_answer_ttl(&empty), None);
        // SOA in the authority section: lifetime 900, minimum 120.
        let mut answer = empty.clone();
        answer[9] = 1;
        answer.extend_from_slice(&[0xC0, 12, 0, 6, 0, 1, 0, 0, 3, 132, 0, 22, 0, 0]);
        answer.extend_from_slice(&[0; 16]);
        answer.extend_from_slice(&120u32.to_be_bytes());
        assert_eq!(dns_answer_ttl(&answer), Some(120));
        let now = std::time::Instant::now();
        let mut cache = DnsCache::new();
        cache.insert(key.clone(), empty, now);
        assert!(cache.get(&key, now).is_none());
        // No such name (3) is kept, a server failure (2) is not.
        answer[3] = 0x82;
        cache.insert(key.clone(), answer.clone(), now);
        assert!(cache.get(&key, now).is_none());
        answer[3] = 0x83;
        cache.insert(key.clone(), answer, now);
        assert!(cache.get(&key, now).is_some());
        assert!(cache.get(&key, now + Duration::from_secs(121)).is_none());
    }

    #[test]
    fn cached_answers_are_rebound_to_the_new_query() {
        let query = [
            0xAB, 0xCD, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0, 7, b'e', b'x', b'a', b'm', b'p', b'l',
            b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1,
        ];
        let old_answer = [
            0x12, 0x34, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0, 7, b'e', b'x', b'a', b'm', b'p', b'l',
            b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1,
        ];
        let bound = rebind_answer(&query, old_answer.to_vec());
        assert_eq!(&bound[..2], &[0xAB, 0xCD]);
    }

    #[test]
    fn servfail_keeps_the_id_and_sets_rcode_2() {
        let query = [
            0xAB, 0xCD, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0, 7, b'e', b'x', b'a', b'm', b'p', b'l',
            b'e', 3, b'c', b'o', b'm', 0, 0, 1, 0, 1,
        ];
        let failure = servfail_for(&query).expect("servfail");
        assert_eq!(&failure[..2], &[0xAB, 0xCD]);
        assert_eq!(failure[2] & 0x80, 0x80);
        assert_eq!(failure[3] & 0x0F, 0x02);
        assert_eq!(&failure[12..], &query[12..]);
    }

    #[test]
    fn ipv6_dns_reply_swaps_addresses_and_fixes_checksum() {
        let mut packet = vec![0u8; 40];
        packet[0] = 0x60;
        packet[4..6].copy_from_slice(&20u16.to_be_bytes());
        packet[6] = 17;
        packet[7] = 64;
        packet[8..24].copy_from_slice(&[0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        packet[24..40].copy_from_slice(&[
            0x26, 0x06, 0x47, 0x00, 0x47, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x11,
        ]);
        packet.extend_from_slice(&53000u16.to_be_bytes());
        packet.extend_from_slice(&53u16.to_be_bytes());
        packet.extend_from_slice(&20u16.to_be_bytes());
        packet.extend_from_slice(&[0, 0]);
        packet.extend_from_slice(&[0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
        let answer = [0xAAu8; 16];
        let reply = build_udp_reply_v6(&packet, &answer).expect("reply");
        assert_eq!(reply.len(), 40 + 8 + 16);
        assert_eq!(reply[0] >> 4, 6);
        assert_eq!(u16::from_be_bytes([reply[4], reply[5]]), 24);
        assert_eq!(&reply[8..24], &packet[24..40]);
        assert_eq!(&reply[24..40], &packet[8..24]);
        assert_eq!(u16::from_be_bytes([reply[40], reply[41]]), 53);
        assert_eq!(u16::from_be_bytes([reply[42], reply[43]]), 53000);
        assert_eq!(&reply[48..], &answer);
    }

    #[test]
    fn malformed_dns_packets_have_no_cache_key() {
        assert_eq!(dns_question_key(&[]), None);
        assert_eq!(dns_question_key(&[0u8; 12]), None);
        assert_eq!(
            dns_question_key(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 63]),
            None
        );
    }
}
