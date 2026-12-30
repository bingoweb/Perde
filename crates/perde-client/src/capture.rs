//! Capture of outbound web (TCP 80/443) and DNS (UDP/TCP 53) traffic.
//!
//! The pure packet helpers run (and are tested) on every platform. The Windows
//! module drives WinDivert with them; other platforms get a stub.

use crate::bridge::{DnsRequest, PortMap, Target, parse_dns_packet, parse_dns_packet_v6};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

/// WinDivert filter for outbound web and DNS packets.
pub const FILTER: &str = "outbound and ((tcp and (tcp.DstPort == 80 or tcp.DstPort == 443 or tcp.DstPort == 53)) or (udp and udp.DstPort == 53))";

/// Outbound filter that never captures the tunnel's own relay connection.
#[must_use]
pub fn outbound_filter(exclude_local_port: u16) -> String {
    if exclude_local_port == 0 {
        FILTER.to_owned()
    } else {
        // WinDivert rejects `not (...)` around a field comparison; `!=` works.
        format!("{FILTER} and (tcp.SrcPort != {exclude_local_port})")
    }
}

/// WinDivert filter for packets coming back to the rewritten connections.
// WinDivert treats loopback packets (our local bridge replies) as outbound, so the
// return filter also matches loopback traffic.
pub const RETURN_FILTER: &str =
    "(inbound or loopback) and ((tcp and tcp.SrcPort == 18080) or (udp and udp.SrcPort == 53))";

/// What the capture loop should do with an outbound IPv4 packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// TCP web/DNS packet rewritten in place to the local bridge; record the mapping.
    Tcp { source_port: u16, target: Target },
    /// UDP DNS query: the packet was consumed and becomes this request.
    Dns(DnsRequest),
}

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

fn transport_checksum(ip: &[u8], ihl: usize, protocol: u8) -> u16 {
    let len = ip.len() - ihl;
    let mut pseudo = Vec::with_capacity(12 + len);
    pseudo.extend_from_slice(&ip[12..16]);
    pseudo.extend_from_slice(&ip[16..20]);
    pseudo.push(0);
    pseudo.push(protocol);
    pseudo.extend_from_slice(&(len as u16).to_be_bytes());
    pseudo.extend_from_slice(&ip[ihl..]);
    checksum(&pseudo)
}

fn refresh_ipv4_and_transport(packet: &mut [u8], ihl: usize, protocol: u8) {
    packet[10..12].copy_from_slice(&[0, 0]);
    let ip_checksum = checksum(&packet[..ihl]);
    packet[10..12].copy_from_slice(&ip_checksum.to_be_bytes());
    let offset = match protocol {
        6 => ihl + 16,
        17 => ihl + 6,
        _ => return,
    };
    if offset + 2 <= packet.len() {
        packet[offset..offset + 2].copy_from_slice(&[0, 0]);
        let mut value = transport_checksum(packet, ihl, protocol);
        if protocol == 17 && value == 0 {
            value = 0xFFFF;
        }
        packet[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
    }
}

/// Inspect an outbound IPv4 packet and rewrite it in place when it is in scope.
#[must_use]
pub fn handle_outbound_ipv4(packet: &mut [u8], bridge_port: u16) -> Option<Action> {
    if packet.len() < 20 {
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
    let total_len = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    if total_len < ihl || total_len > packet.len() {
        return None;
    }
    let protocol = packet[9];
    let source_port = u16::from_be_bytes([packet[ihl], packet[ihl + 1]]);
    let dest_port = u16::from_be_bytes([packet[ihl + 2], packet[ihl + 3]]);
    let mut dest_octets = [0u8; 4];
    dest_octets.copy_from_slice(&packet[16..20]);
    let dest_ip = Ipv4Addr::from(dest_octets);

    if protocol == 17 && dest_port == 53 {
        let request = parse_dns_packet(&packet[..total_len])?;
        return Some(Action::Dns(request));
    }
    if protocol == 6 && matches!(dest_port, 53 | 80 | 443) {
        if dest_ip.is_loopback() {
            return None;
        }
        // Rewrite to this machine's own local address: Windows delivers packets to its
        // own IP locally, while packets to 127.0.0.1 with a LAN source are dropped.
        let local_octets = [packet[12], packet[13], packet[14], packet[15]];
        packet[16..20].copy_from_slice(&local_octets);
        packet[ihl + 2..ihl + 4].copy_from_slice(&bridge_port.to_be_bytes());
        refresh_ipv4_and_transport(packet, ihl, 6);
        return Some(Action::Tcp {
            source_port,
            target: Target {
                host: dest_ip.to_string(),
                port: dest_port,
            },
        });
    }
    None
}

/// Restore the original source address and port on a bridge reply packet.
#[must_use]
pub fn handle_return_ipv4(packet: &mut [u8], bridge_port: u16, ports: &PortMap) -> bool {
    if packet.len() < 20 || packet[0] >> 4 != 4 {
        return false;
    }
    let ihl = usize::from(packet[0] & 0x0F) * 4;
    if ihl < 20 || packet.len() < ihl + 8 || packet[9] != 6 {
        return false;
    }
    let source_port = u16::from_be_bytes([packet[ihl], packet[ihl + 1]]);
    let dest_port = u16::from_be_bytes([packet[ihl + 2], packet[ihl + 3]]);
    if source_port != bridge_port {
        return false;
    }
    let Some(target) = ports.get(dest_port) else {
        return false;
    };
    let Ok(ip) = target.host.parse::<Ipv4Addr>() else {
        return false;
    };
    packet[12..16].copy_from_slice(&ip.octets());
    packet[ihl..ihl + 2].copy_from_slice(&target.port.to_be_bytes());
    refresh_ipv4_and_transport(packet, ihl, 6);
    true
}

fn refresh_ipv6_transport(packet: &mut [u8], next_header: u8) {
    let offset = match next_header {
        6 => 40 + 16,
        17 => 40 + 6,
        _ => return,
    };
    if packet.len() < 48 || offset + 2 > packet.len() {
        return;
    }
    let payload_len = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    let upper_len = payload_len.min(packet.len() - 40);
    if upper_len < 8 {
        return;
    }
    packet[offset..offset + 2].copy_from_slice(&[0, 0]);
    let mut pseudo = Vec::with_capacity(40 + upper_len);
    pseudo.extend_from_slice(&packet[8..24]);
    pseudo.extend_from_slice(&packet[24..40]);
    pseudo.extend_from_slice(&(upper_len as u32).to_be_bytes());
    pseudo.extend_from_slice(&[0, 0, 0, next_header]);
    pseudo.extend_from_slice(&packet[40..40 + upper_len]);
    let mut value = checksum(&pseudo);
    if next_header == 17 && value == 0 {
        value = 0xFFFF;
    }
    packet[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

/// Inspect an outbound IPv6 packet and rewrite it in place when it is in scope.
/// Only TCP 80/443/53 and UDP 53 with no extension headers are handled.
#[must_use]
pub fn handle_outbound_ipv6(packet: &mut [u8], bridge_port: u16) -> Option<Action> {
    if packet.len() < 48 || packet[0] >> 4 != 6 {
        return None;
    }
    let next_header = packet[6];
    let payload_len = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    if payload_len < 8 || 40 + payload_len > packet.len() {
        return None;
    }
    let source_port = u16::from_be_bytes([packet[40], packet[41]]);
    let dest_port = u16::from_be_bytes([packet[42], packet[43]]);
    let mut dest_bytes = [0u8; 16];
    dest_bytes.copy_from_slice(&packet[24..40]);
    let dest_ip = Ipv6Addr::from(dest_bytes);
    if dest_ip.is_loopback() {
        return None;
    }
    if next_header == 17 && dest_port == 53 {
        let request = parse_dns_packet_v6(&packet[..40 + payload_len])?;
        return Some(Action::Dns(request));
    }
    if next_header == 6 && matches!(dest_port, 53 | 80 | 443) {
        let mut local = [0u8; 16];
        local.copy_from_slice(&packet[8..24]);
        packet[24..40].copy_from_slice(&local);
        packet[42..44].copy_from_slice(&bridge_port.to_be_bytes());
        refresh_ipv6_transport(packet, 6);
        return Some(Action::Tcp {
            source_port,
            target: Target {
                host: dest_ip.to_string(),
                port: dest_port,
            },
        });
    }
    None
}

/// Restore the original source address and port on an IPv6 bridge reply packet.
#[must_use]
pub fn handle_return_ipv6(packet: &mut [u8], bridge_port: u16, ports: &PortMap) -> bool {
    if packet.len() < 48 || packet[0] >> 4 != 6 || packet[6] != 6 {
        return false;
    }
    let source_port = u16::from_be_bytes([packet[40], packet[41]]);
    let dest_port = u16::from_be_bytes([packet[42], packet[43]]);
    if source_port != bridge_port {
        return false;
    }
    let Some(target) = ports.get(dest_port) else {
        return false;
    };
    let Ok(ip) = target.host.parse::<Ipv6Addr>() else {
        return false;
    };
    packet[8..24].copy_from_slice(&ip.octets());
    packet[40..42].copy_from_slice(&target.port.to_be_bytes());
    refresh_ipv6_transport(packet, 6);
    true
}

/// Running capture loop.
pub struct Capture {
    #[cfg(windows)]
    inner: win::WinCapture,
}

impl Capture {
    /// Start capturing; packets flow into the port map, the DNS channel and the injector.
    pub fn start(
        bridge_port: u16,
        exclude_local_port: u16,
        ports: Arc<PortMap>,
        dns_tx: tokio::sync::mpsc::UnboundedSender<DnsRequest>,
        inject_rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    ) -> Result<Self, String> {
        #[cfg(windows)]
        {
            let inner =
                win::WinCapture::start(bridge_port, exclude_local_port, ports, dns_tx, inject_rx)?;
            Ok(Self { inner })
        }
        #[cfg(not(windows))]
        {
            let _ = (bridge_port, exclude_local_port, ports, dns_tx, inject_rx);
            Err("capture is only available on Windows".to_owned())
        }
    }

    /// Stop capturing and release the WinDivert handles.
    pub fn stop(&mut self) {
        #[cfg(windows)]
        self.inner.stop();
    }
}

#[cfg(windows)]
mod win {
    use super::{
        Action, RETURN_FILTER, handle_outbound_ipv4, handle_outbound_ipv6, handle_return_ipv4,
        handle_return_ipv6,
    };
    use crate::bridge::{DnsRequest, PortMap};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use tokio::sync::mpsc;
    use windivert::address::WinDivertAddress;
    use windivert::packet::WinDivertPacket;
    use windivert::prelude::{
        CloseAction, NetworkLayer, WinDivert, WinDivertFlags, WinDivertShutdownMode,
    };

    /// WinDivert documents its handle as safe to share between threads; this wrapper
    /// exposes that through `Arc` while keeping shutdown/close (`&mut self`) callable.
    struct SharedHandle(*mut WinDivert<NetworkLayer>);

    // SAFETY: WinDivertSend/WinDivertRecv/WinDivertShutdown are thread-safe on one handle.
    unsafe impl Send for SharedHandle {}
    unsafe impl Sync for SharedHandle {}

    impl SharedHandle {
        fn new(filter: &str) -> Result<Self, String> {
            let handle = WinDivert::network(filter, 0, WinDivertFlags::new())
                .map_err(|err| format!("WinDivert open failed: {err}"))?;
            Ok(Self(Box::into_raw(Box::new(handle))))
        }

        fn recv(&self, buffer: &mut [u8]) -> Option<(Vec<u8>, WinDivertAddress<NetworkLayer>)> {
            // SAFETY: the pointer comes from Box::into_raw and lives as long as the Arc.
            let packet = unsafe { (*self.0).recv(Some(buffer)).ok()? };
            Some((packet.data.to_vec(), packet.address.clone()))
        }

        /// Re-inject with the packet's own address: the interface index and direction
        /// flags are required for Windows to deliver the packet to the right stack.
        fn send(&self, data: Vec<u8>, address: &WinDivertAddress<NetworkLayer>) {
            #[allow(unsafe_code)]
            let mut packet = unsafe { WinDivertPacket::<NetworkLayer>::new(data) };
            packet.address = address.clone();
            let _ = unsafe { (*self.0).send(&packet) };
        }

        /// Inject a brand-new inbound packet (a DNS reply) on the outbound handle.
        fn send_new_inbound(&self, data: Vec<u8>) {
            #[allow(unsafe_code)]
            let mut packet = unsafe { WinDivertPacket::<NetworkLayer>::new(data) };
            #[allow(unsafe_code)]
            let mut address = unsafe { WinDivertAddress::<NetworkLayer>::new() };
            address.set_outbound(false);
            packet.address = address;
            let _ = unsafe { (*self.0).send(&packet) };
        }

        fn shutdown_and_close(&self) {
            // SAFETY: the raw handle is valid for the lifetime of the SharedHandle;
            // shutdown/close run while worker threads are blocked in recv, which is
            // why the threads hold Arc clones and get_mut cannot be used.
            unsafe {
                let handle = &mut *self.0;
                let _ = handle.shutdown(WinDivertShutdownMode::Both);
                let _ = handle.close(CloseAction::Nothing);
            }
        }
    }

    impl Drop for SharedHandle {
        fn drop(&mut self) {
            // SAFETY: last owner, handle was created with Box::into_raw.
            unsafe {
                drop(Box::from_raw(self.0));
            }
        }
    }

    pub struct WinCapture {
        outbound: Arc<SharedHandle>,
        inbound: Arc<SharedHandle>,
        worker: Option<JoinHandle<()>>,
        returner: Option<JoinHandle<()>>,
        injector: Option<JoinHandle<()>>,
    }

    impl WinCapture {
        pub fn start(
            bridge_port: u16,
            exclude_local_port: u16,
            ports: Arc<PortMap>,
            dns_tx: mpsc::UnboundedSender<DnsRequest>,
            mut inject_rx: mpsc::UnboundedReceiver<Vec<u8>>,
        ) -> Result<Self, String> {
            let filter = super::outbound_filter(exclude_local_port);
            let outbound = Arc::new(SharedHandle::new(&filter)?);
            let inbound = Arc::new(SharedHandle::new(RETURN_FILTER)?);

            let worker_out = Arc::clone(&outbound);
            let worker_ports = Arc::clone(&ports);
            let worker = std::thread::Builder::new()
                .name("perde-capture-out".to_owned())
                .spawn(move || {
                    let mut buffer = vec![0u8; 65_535];
                    while let Some((mut data, address)) = worker_out.recv(&mut buffer) {
                        let action = match data.first().copied().unwrap_or(0) >> 4 {
                            4 => handle_outbound_ipv4(&mut data, bridge_port),
                            6 => handle_outbound_ipv6(&mut data, bridge_port),
                            _ => None,
                        };
                        match action {
                            Some(Action::Tcp {
                                source_port,
                                target,
                            }) => {
                                worker_ports.insert(source_port, target);
                                worker_out.send(data, &address);
                            }
                            Some(Action::Dns(request)) => {
                                let _ = dns_tx.send(request);
                            }
                            None => worker_out.send(data, &address),
                        }
                    }
                })
                .map_err(|err| format!("cannot start capture thread: {err}"))?;

            let worker_in = Arc::clone(&inbound);
            let worker_ports = Arc::clone(&ports);
            let returner = std::thread::Builder::new()
                .name("perde-capture-in".to_owned())
                .spawn(move || {
                    let mut buffer = vec![0u8; 65_535];
                    while let Some((mut data, address)) = worker_in.recv(&mut buffer) {
                        // Unhandled packets (for example injected DNS replies) pass through unchanged.
                        match data.first().copied().unwrap_or(0) >> 4 {
                            4 => {
                                let _ = handle_return_ipv4(&mut data, bridge_port, &worker_ports);
                            }
                            6 => {
                                let _ = handle_return_ipv6(&mut data, bridge_port, &worker_ports);
                            }
                            _ => {}
                        }
                        let mut inbound = address.clone();
                        inbound.set_outbound(false);
                        worker_in.send(data, &inbound);
                    }
                })
                .map_err(|err| format!("cannot start return thread: {err}"))?;

            let inject_out = Arc::clone(&outbound);
            let injector = std::thread::Builder::new()
                .name("perde-inject".to_owned())
                .spawn(move || {
                    while let Some(reply) = inject_rx.blocking_recv() {
                        inject_out.send_new_inbound(reply);
                    }
                })
                .map_err(|err| format!("cannot start injector thread: {err}"))?;

            Ok(Self {
                outbound,
                inbound,
                worker: Some(worker),
                returner: Some(returner),
                injector: Some(injector),
            })
        }

        pub fn stop(&mut self) {
            self.outbound.shutdown_and_close();
            self.inbound.shutdown_and_close();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
            if let Some(returner) = self.returner.take() {
                let _ = returner.join();
            }
            if let Some(injector) = self.injector.take() {
                let _ = injector.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tcp_syn_to(dest: [u8; 4], dest_port: u16) -> Vec<u8> {
        let mut ip = vec![0u8; 20];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&40u16.to_be_bytes());
        ip[8] = 64;
        ip[9] = 6;
        ip[12..16].copy_from_slice(&[192, 168, 1, 50]);
        ip[16..20].copy_from_slice(&dest);
        let mut tcp = vec![0u8; 20];
        tcp[0..2].copy_from_slice(&50000u16.to_be_bytes());
        tcp[2..4].copy_from_slice(&dest_port.to_be_bytes());
        tcp[12] = 0x50;
        tcp[13] = 0x02;
        let mut packet = ip;
        packet.extend_from_slice(&tcp);
        packet
    }

    #[test]
    fn rewrites_web_tcp_to_bridge() {
        let mut packet = tcp_syn_to([93, 184, 216, 34], 443);
        let action = handle_outbound_ipv4(&mut packet, 18080).expect("action");
        match action {
            Action::Tcp {
                source_port,
                target,
            } => {
                assert_eq!(source_port, 50000);
                assert_eq!(target.host, "93.184.216.34");
                assert_eq!(target.port, 443);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(&packet[16..20], &[192, 168, 1, 50]);
        assert_eq!(u16::from_be_bytes([packet[22], packet[23]]), 18080);
        assert_eq!(checksum(&packet[..20]), 0);
        assert_eq!(transport_checksum(&packet, 20, 6), 0);
    }

    #[test]
    fn ignores_unrelated_tcp_ports_and_loopback() {
        let mut packet = tcp_syn_to([93, 184, 216, 34], 22);
        assert_eq!(handle_outbound_ipv4(&mut packet, 18080), None);
        let mut loopback = tcp_syn_to([127, 0, 0, 1], 443);
        assert_eq!(handle_outbound_ipv4(&mut loopback, 18080), None);
    }

    #[test]
    fn dns_udp_query_is_consumed() {
        let mut ip = vec![0u8; 20];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&40u16.to_be_bytes());
        ip[9] = 17;
        ip[12..16].copy_from_slice(&[192, 168, 1, 50]);
        ip[16..20].copy_from_slice(&[1, 1, 1, 1]);
        let mut udp = vec![0u8; 8];
        udp[0..2].copy_from_slice(&53000u16.to_be_bytes());
        udp[2..4].copy_from_slice(&53u16.to_be_bytes());
        udp[4..6].copy_from_slice(&20u16.to_be_bytes());
        let mut packet = ip;
        packet.extend_from_slice(&udp);
        packet.extend_from_slice(&[0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
        let action = handle_outbound_ipv4(&mut packet, 18080).expect("action");
        match action {
            Action::Dns(request) => assert_eq!(request.query.len(), 12),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn restores_bridge_reply_source() {
        let ports = PortMap::new();
        ports.insert(
            50000,
            Target {
                host: "93.184.216.34".to_owned(),
                port: 443,
            },
        );
        let mut reply = vec![0u8; 40];
        reply[0] = 0x45;
        reply[2..4].copy_from_slice(&40u16.to_be_bytes());
        reply[9] = 6;
        reply[12..16].copy_from_slice(&[127, 0, 0, 1]);
        reply[16..20].copy_from_slice(&[192, 168, 1, 50]);
        reply[20..22].copy_from_slice(&18080u16.to_be_bytes());
        reply[22..24].copy_from_slice(&50000u16.to_be_bytes());
        assert!(handle_return_ipv4(&mut reply, 18080, &ports));
        assert_eq!(&reply[12..16], &[93, 184, 216, 34]);
        assert_eq!(u16::from_be_bytes([reply[20], reply[21]]), 443);
        assert_eq!(checksum(&reply[..20]), 0);
    }

    #[test]
    fn outbound_filter_excludes_the_tunnel_port_only() {
        assert_eq!(outbound_filter(0), super::FILTER);
        let filter = outbound_filter(55555);
        assert!(filter.contains("and (tcp.SrcPort != 55555)"));
        assert!(filter.starts_with(super::FILTER));
        assert!(!outbound_filter(0).contains("SrcPort"));
    }

    fn tcp_syn_v6_to(dest: [u8; 16], dest_port: u16) -> Vec<u8> {
        let mut packet = vec![0u8; 40];
        packet[0] = 0x60;
        packet[4..6].copy_from_slice(&20u16.to_be_bytes());
        packet[6] = 6;
        packet[7] = 64;
        packet[8..24].copy_from_slice(&[0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        packet[24..40].copy_from_slice(&dest);
        packet.extend_from_slice(&50000u16.to_be_bytes());
        packet.extend_from_slice(&dest_port.to_be_bytes());
        packet.extend_from_slice(&[0u8; 16]);
        packet[40 + 12] = 0x50;
        packet[40 + 13] = 0x02;
        packet
    }

    #[test]
    fn rewrites_web_tcp_v6_to_bridge_and_back() {
        let dest = [
            0x26, 0x06, 0x47, 0x00, 0x47, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x11,
        ];
        let mut packet = tcp_syn_v6_to(dest, 443);
        let action = handle_outbound_ipv6(&mut packet, 18080).expect("action");
        match action {
            Action::Tcp {
                source_port,
                target,
            } => {
                assert_eq!(source_port, 50000);
                assert_eq!(target.port, 443);
                assert_eq!(target.host, "2606:4700:4700::1111");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(&packet[24..40], &packet[8..24]);
        assert_eq!(u16::from_be_bytes([packet[42], packet[43]]), 18080);

        let ports = PortMap::new();
        ports.insert(
            50000,
            Target {
                host: "2606:4700:4700::1111".to_owned(),
                port: 443,
            },
        );
        let mut reply = tcp_syn_v6_to([0; 16], 0);
        reply[24..40].copy_from_slice(&[0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        reply[40..42].copy_from_slice(&18080u16.to_be_bytes());
        reply[42..44].copy_from_slice(&50000u16.to_be_bytes());
        assert!(handle_return_ipv6(&mut reply, 18080, &ports));
        assert_eq!(&reply[8..24], &dest);
        assert_eq!(u16::from_be_bytes([reply[40], reply[41]]), 443);
    }

    #[test]
    fn ignores_loopback_ipv6() {
        let mut packet = tcp_syn_v6_to([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], 443);
        assert_eq!(handle_outbound_ipv6(&mut packet, 18080), None);
    }

    #[test]
    fn filter_covers_only_web_and_dns() {
        assert!(FILTER.contains("tcp.DstPort == 80"));
        assert!(FILTER.contains("tcp.DstPort == 443"));
        assert!(FILTER.contains("udp.DstPort == 53"));
        assert!(!FILTER.contains("22"));
        assert!(RETURN_FILTER.contains("inbound"));
        assert!(RETURN_FILTER.contains("18080"));
    }
}
