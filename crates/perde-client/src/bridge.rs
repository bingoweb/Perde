//! Local bridge: accepts TCP connections rewritten by the capture layer, pipes them
//! through the tunnel, and answers DNS requests.

use crate::tunnel::Tunnel;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// A destination an application wanted to reach before the capture layer rewrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

/// Mapping from the application's source port to the original destination.
#[derive(Debug, Default)]
pub struct PortMap {
    inner: Mutex<HashMap<u16, Target>>,
}

impl PortMap {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, source_port: u16, target: Target) {
        self.inner
            .lock()
            .expect("port map lock")
            .insert(source_port, target);
    }

    #[must_use]
    pub fn get(&self, source_port: u16) -> Option<Target> {
        self.inner
            .lock()
            .expect("port map lock")
            .get(&source_port)
            .cloned()
    }

    pub fn remove(&self, source_port: u16) -> Option<Target> {
        self.inner
            .lock()
            .expect("port map lock")
            .remove(&source_port)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.lock().expect("port map lock").len()
    }

    #[must_use]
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
}

/// Rewritten packets to inject back into the network stack (inbound direction).
pub type InjectSender = mpsc::UnboundedSender<Vec<u8>>;

/// TCP port the capture layer rewrites web traffic to.
pub const DEFAULT_BRIDGE_PORT: u16 = 18080;

fn checksum(bytes: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let (pairs, rest) = bytes.as_chunks::<2>();
    for pair in pairs {
        sum += u32::from(u16::from_be_bytes(*pair));
    }
    if let Some(rest) = rest.first() {
        sum += u32::from(*rest) << 8;
    }
    while (sum >> 16) != 0 {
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
    let ip_checksum = checksum(&out[..ihl]);
    out[10..12].copy_from_slice(&ip_checksum.to_be_bytes());

    out[udp..udp + 2].copy_from_slice(&dest_port);
    out[udp + 2..udp + 4].copy_from_slice(&source_port);
    out[udp + 4..udp + 6].copy_from_slice(&(udp_len as u16).to_be_bytes());
    out[udp + 6..udp + 8].copy_from_slice(&[0, 0]);
    out[udp + 8..].copy_from_slice(answer);

    let mut pseudo = Vec::with_capacity(12 + udp_len);
    pseudo.extend_from_slice(&dst);
    pseudo.extend_from_slice(&src);
    pseudo.push(0);
    pseudo.push(17);
    pseudo.extend_from_slice(&(udp_len as u16).to_be_bytes());
    pseudo.extend_from_slice(&out[udp..]);
    let mut udp_checksum = checksum(&pseudo);
    if udp_checksum == 0 {
        udp_checksum = 0xFFFF;
    }
    out[udp + 6..udp + 8].copy_from_slice(&udp_checksum.to_be_bytes());
    Some(out)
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
    })
}

/// Run the bridge: accept rewritten TCP connections on `listener`, answer DNS requests.
pub async fn run(
    listener: TcpListener,
    tunnel: Arc<Tunnel>,
    ports: Arc<PortMap>,
    mut dns_rx: mpsc::UnboundedReceiver<DnsRequest>,
    inject_tx: InjectSender,
) {
    let dns_tunnel = Arc::clone(&tunnel);
    tokio::spawn(async move {
        while let Some(request) = dns_rx.recv().await {
            let Ok(answer) = dns_tunnel.resolve(&request.query).await else {
                continue;
            };
            if let Some(reply) = build_udp_reply(&request.packet, &answer) {
                let _ = inject_tx.send(reply);
            }
        }
    });
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            break;
        };
        let tunnel = Arc::clone(&tunnel);
        let ports = Arc::clone(&ports);
        tokio::spawn(async move {
            handle_connection(stream, peer, tunnel, ports).await;
        });
    }
}

async fn handle_connection(
    stream: TcpStream,
    peer: SocketAddr,
    tunnel: Arc<Tunnel>,
    ports: Arc<PortMap>,
) {
    let Some(target) = ports.get(peer.port()) else {
        return;
    };
    let _ = stream.set_nodelay(true);
    let Ok(mut handle) = tunnel.open_tcp(&target.host, target.port).await else {
        ports.remove(peer.port());
        return;
    };
    let (mut reader, mut writer) = stream.into_split();
    let mut buf = vec![0u8; 16_384];
    loop {
        tokio::select! {
            read = reader.read(&mut buf) => {
                match read {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if handle.send(&buf[..read]).is_err() {
                            break;
                        }
                    }
                }
            }
            chunk = handle.recv() => {
                match chunk {
                    Some(chunk) => {
                        if writer.write_all(&chunk).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
    }
    let _ = writer.shutdown().await;
    ports.remove(peer.port());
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

    #[test]
    fn port_map_insert_lookup_remove() {
        let map = PortMap::new();
        assert!(map.is_empty());
        map.insert(
            53000,
            Target {
                host: "example.com".to_owned(),
                port: 443,
            },
        );
        assert_eq!(map.len(), 1);
        assert_eq!(
            map.get(53000),
            Some(Target {
                host: "example.com".to_owned(),
                port: 443
            })
        );
        assert_eq!(map.get(53001), None);
        assert!(map.remove(53000).is_some());
        assert!(map.is_empty());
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
        assert_eq!(checksum(&reply[..20]), 0);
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
}
