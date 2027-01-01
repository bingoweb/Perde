//! Target checks and DNS forwarding for the relay.

use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

/// True when a target address must never be reached through the relay.
#[must_use]
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || octets[0] == 0
                || (octets[0] == 100 && (octets[1] & 0xC0) == 64)
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
                || (octets[0] == 198 && (octets[1] & 0xFE) == 18)
                || (octets[0] == 192 && octets[1] == 88 && octets[2] == 99)
                || octets[0] >= 240
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unspecified()
                || (first & 0xFE00) == 0xFC00
                || (first & 0xFFC0) == 0xFE80
                || first == 0x2002
                || (first == 0x0064 && v6.segments()[1] == 0xFF9B)
                || first == 0
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_blocked_ip(IpAddr::V4(v4)))
        }
    }
}

/// Resolve a host to candidate addresses.
pub async fn resolve_target(host: &str, port: u16) -> Result<Vec<IpAddr>, String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    match tokio::net::lookup_host((host, port)).await {
        Ok(addrs) => {
            let ips: Vec<IpAddr> = addrs.map(|addr| addr.ip()).collect();
            if ips.is_empty() {
                Err("resolve failed".to_owned())
            } else {
                Ok(ips)
            }
        }
        Err(_) => Err("resolve failed".to_owned()),
    }
}

/// True when nothing listens at an address. A resolver that is merely slow is not down.
pub(crate) fn is_down(err: &std::io::Error) -> bool {
    err.kind() == ErrorKind::ConnectionRefused
}

/// Send one DNS query to the upstream resolver and return the raw answer packet.
/// The fallback is asked only while the resolver is not running: it belongs to
/// someone else, who would see the names.
pub async fn resolve_dns(
    query: &[u8],
    upstream: SocketAddr,
    fallback: Option<SocketAddr>,
    timeout: Duration,
) -> Option<Vec<u8>> {
    match (ask(query, upstream, timeout).await, fallback) {
        // Windows reports an unused UDP port as a reset.
        (Err(err), Some(other)) if is_down(&err) || err.kind() == ErrorKind::ConnectionReset => {
            ask(query, other, timeout).await.ok()?
        }
        (answer, _) => answer.ok()?,
    }
}

async fn ask(
    query: &[u8],
    upstream: SocketAddr,
    timeout: Duration,
) -> std::io::Result<Option<Vec<u8>>> {
    let bind = if upstream.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let socket = UdpSocket::bind(bind).await?;
    // Connect the socket so only datagrams from the upstream resolver are accepted.
    socket.connect(upstream).await?;
    let mut buf = [0u8; 4096];
    // Ask a second time before giving up: a single lost packet is not a failure.
    for wait in [timeout / 5, timeout / 5 * 4] {
        socket.send(query).await?;
        if let Ok(read) = tokio::time::timeout(wait, socket.recv(&mut buf)).await {
            return Ok(Some(buf[..read?].to_vec()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[tokio::test]
    async fn a_lost_dns_packet_is_asked_again() {
        let stub = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let upstream = stub.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            stub.recv_from(&mut buf).await.unwrap();
            let (read, peer) = stub.recv_from(&mut buf).await.unwrap();
            stub.send_to(&buf[..read], peer).await.unwrap();
        });
        let answer = resolve_dns(b"query", upstream, None, Duration::from_secs(1)).await;
        assert_eq!(answer.as_deref(), Some(&b"query"[..]));
    }

    #[tokio::test]
    async fn the_fallback_is_asked_only_while_the_resolver_is_not_running() {
        let echo = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let fallback = Some(echo.local_addr().unwrap());
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            while let Ok((read, peer)) = echo.recv_from(&mut buf).await {
                echo.send_to(&buf[..read], peer).await.unwrap();
            }
        });
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let upstream = silent.local_addr().unwrap();
        let limit = Duration::from_millis(300);
        assert_eq!(resolve_dns(b"name", upstream, fallback, limit).await, None);
        drop(silent);
        let answer = resolve_dns(b"name", upstream, fallback, limit).await;
        assert_eq!(answer.as_deref(), Some(&b"name"[..]));
        assert_eq!(resolve_dns(b"name", upstream, None, limit).await, None);
    }

    #[test]
    fn blocks_private_and_special_addresses() {
        for ip in [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(169, 254, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(255, 255, 255, 255)),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001)),
        ] {
            assert!(is_blocked_ip(ip), "{ip} should be blocked");
        }
    }

    #[test]
    fn blocks_reserved_and_translation_ranges() {
        for ip in [
            IpAddr::V4(Ipv4Addr::new(0, 1, 2, 3)),
            IpAddr::V4(Ipv4Addr::new(192, 0, 0, 8)),
            IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(240, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0x2002, 0x0a00, 0, 0, 0, 0, 0, 1)),
            IpAddr::V6(Ipv6Addr::new(0x64, 0xff9b, 0, 0, 0, 0, 0x0a00, 0x0001)),
        ] {
            assert!(is_blocked_ip(ip), "{ip} should be blocked");
        }
    }

    #[test]
    fn allows_public_addresses() {
        for ip in [
            IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)),
        ] {
            assert!(!is_blocked_ip(ip), "{ip} should be allowed");
        }
    }
}
