//! Capture of outbound web (TCP 80/443) and DNS (UDP/TCP 53) traffic.
//!
//! The pure packet helpers run (and are tested) on every platform. The Windows
//! module drives WinDivert with them; other platforms get a stub.

use crate::bridge::{DnsRequest, PortMap, Target, checksum, parse_dns_packet, parse_dns_packet_v6};
use crate::health::TrafficHealth;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

/// WinDivert filter for outbound web and DNS packets.
pub const FILTER: &str = "outbound and ((tcp and (tcp.DstPort == 80 or tcp.DstPort == 443 or tcp.DstPort == 53)) or (udp and udp.DstPort == 53))";

/// Perde's own connections to the relay, which must not enter the tunnel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwnLinks {
    /// Local port of the tunnel in use (0 = none).
    pub tunnel_port: u16,
    /// Local port and relay address of a connection that may replace it.
    pub standby: Option<(u16, IpAddr)>,
}

/// Outbound filter that never captures Perde's own relay connections.
#[must_use]
pub fn outbound_filter(own: OwnLinks) -> String {
    let mut filter = FILTER.to_owned();
    // WinDivert rejects `not (...)` around a field comparison; `!=` works.
    if own.tunnel_port != 0 {
        filter += &format!(" and (udp or tcp.SrcPort != {})", own.tunnel_port);
    }
    // The port is not in use all the time, so only the way to the relay is free. A
    // comparison with an address of the other family is never true.
    if let Some((port, server)) = own.standby {
        filter += &match server {
            IpAddr::V4(ip) => {
                format!(" and (udp or ipv6 or tcp.SrcPort != {port} or ip.DstAddr != {ip})")
            }
            IpAddr::V6(ip) => {
                format!(" and (udp or ip or tcp.SrcPort != {port} or ipv6.DstAddr != {ip})")
            }
        };
    }
    filter
}

/// WinDivert filter for packets coming back to the rewritten connections.
// WinDivert treats loopback packets (our local bridge replies) as outbound, so the
// return filter also matches loopback traffic.
pub fn return_filter(port: u16) -> String {
    format!(
        "(inbound or loopback) and ((tcp and tcp.SrcPort == {port}) or (udp and udp.SrcPort == 53))"
    )
}

/// What the capture loop should do with an outbound IPv4 packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// TCP web/DNS packet rewritten in place to the local bridge; record the mapping.
    Tcp { source_port: u16, target: Target },
    /// UDP DNS query: the packet was consumed and becomes this request.
    Dns(DnsRequest),
}

fn transport_checksum(ip: &[u8], ihl: usize, protocol: u8) -> u16 {
    let [high, low] = ((ip.len() - ihl) as u16).to_be_bytes();
    checksum(&[&ip[12..20], &[0, protocol, high, low], &ip[ihl..]])
}

fn refresh_ipv4_and_transport(packet: &mut [u8], ihl: usize, protocol: u8) {
    packet[10..12].copy_from_slice(&[0, 0]);
    let ip_checksum = checksum(&[&packet[..ihl]]);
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
                ip: dest_ip.into(),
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
    let Some((original, target)) = ports.original(dest_port) else {
        return false;
    };
    let IpAddr::V4(ip) = target.ip else {
        return false;
    };
    packet[ihl + 2..ihl + 4].copy_from_slice(&original.to_be_bytes());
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
    let mut value = checksum(&[
        &packet[8..40],
        &(upper_len as u32).to_be_bytes(),
        &[0, 0, 0, next_header],
        &packet[40..40 + upper_len],
    ]);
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
                ip: dest_ip.into(),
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
    let Some((original, target)) = ports.original(dest_port) else {
        return false;
    };
    let IpAddr::V6(ip) = target.ip else {
        return false;
    };
    packet[42..44].copy_from_slice(&original.to_be_bytes());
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
        own: OwnLinks,
        ports: Arc<PortMap>,
        dns_tx: tokio::sync::mpsc::Sender<DnsRequest>,
        inject_rx: tokio::sync::mpsc::Receiver<crate::bridge::Injection>,
        health: Arc<TrafficHealth>,
    ) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            let inner = win::WinCapture::start(bridge_port, own, ports, dns_tx, inject_rx, health)?;
            Ok(Self { inner })
        }
        #[cfg(not(windows))]
        {
            let _ = (bridge_port, own, ports, dns_tx, inject_rx, health);
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "capture is only available on Windows",
            ))
        }
    }

    /// Stop capturing and release the WinDivert handles.
    pub fn is_finished(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.is_finished()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub fn stop(&mut self) {
        #[cfg(windows)]
        self.inner.stop();
    }
}

#[cfg(windows)]
pub use win::Tap;

/// Only Windows lets Perde listen at the network card.
#[cfg(not(windows))]
pub struct Tap;

#[cfg(not(windows))]
impl Tap {
    pub fn open(_: bool, _: impl FnMut(&[u8]) + Send + 'static) -> std::io::Result<Self> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
mod win {
    use super::{
        Action, OwnLinks, handle_outbound_ipv4, handle_outbound_ipv6, handle_return_ipv4,
        handle_return_ipv6, return_filter,
    };
    use crate::bridge::{DnsRequest, PortMap};
    use crate::health::TrafficHealth;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::JoinHandle;
    use tokio::sync::mpsc;
    use windivert_sys::{self as sys, address::WINDIVERT_ADDRESS as Address};
    use windows::Win32::Foundation::HANDLE;

    // The native handle supports concurrent send, receive and shutdown.
    // Only the last Arc closes it, after all calls have returned.
    struct SharedHandle(HANDLE);
    impl SharedHandle {
        fn new(filter: &str) -> std::io::Result<Self> {
            Self::with(filter, 0, sys::WinDivertFlags::new())
        }

        fn with(filter: &str, priority: i16, flags: sys::WinDivertFlags) -> std::io::Result<Self> {
            let filter = std::ffi::CString::new(filter)?;
            // SAFETY: filter stays alive for the call and has a terminating NUL.
            let handle = unsafe {
                sys::WinDivertOpen(
                    filter.as_ptr(),
                    sys::WinDivertLayer::Network,
                    priority,
                    flags,
                )
            };
            if handle.is_invalid() {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        /// Wait for a packet; it stays in `buffer`, because copying each one costs.
        fn recv<'a>(&self, buffer: &'a mut [u8]) -> Option<(&'a mut [u8], Address)> {
            let mut address = Address::default();
            let mut len = 0;
            // SAFETY: all outputs are exclusive and the buffer length is exact.
            let ok = unsafe {
                sys::WinDivertRecv(
                    self.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len().try_into().ok()?,
                    &raw mut len,
                    &raw mut address,
                )
            };
            if !ok.as_bool() {
                return None;
            }
            Some((buffer.get_mut(..len as usize)?, address))
        }

        fn send(&self, data: &[u8], address: &Address) -> bool {
            // SAFETY: synchronous call borrows both buffers until it returns.
            unsafe {
                sys::WinDivertSend(
                    self.0,
                    data.as_ptr().cast(),
                    data.len() as u32,
                    std::ptr::null_mut(),
                    address,
                )
                .as_bool()
            }
        }

        fn shutdown(&self) {
            // SAFETY: shutdown wakes receivers without closing their handle.
            unsafe {
                let _ = sys::WinDivertShutdown(self.0, sys::WinDivertShutdownMode::Both);
            }
        }
    }
    impl Drop for SharedHandle {
        fn drop(&mut self) {
            // SAFETY: final owner, no outstanding calls.
            unsafe {
                let _ = sys::WinDivertClose(self.0);
            }
        }
    }

    /// Hears a copy of every packet in one direction; changes and delays none.
    pub struct Tap {
        handle: Arc<SharedHandle>,
        worker: Option<JoinHandle<()>>,
    }

    impl Tap {
        /// A packet that Perde puts back is heard only by handles behind its own, so the
        /// network card is first in line for what comes in and last for what goes out.
        pub fn open(
            outgoing: bool,
            mut hear: impl FnMut(&[u8]) + Send + 'static,
        ) -> std::io::Result<Self> {
            let (filter, priority) = if outgoing {
                ("outbound and !loopback", -1_000)
            } else {
                ("inbound and !loopback", 1_000)
            };
            let flags = sys::WinDivertFlags::new().set_sniff().set_recv_only();
            let handle = Arc::new(SharedHandle::with(filter, priority, flags)?);
            let listener = Arc::clone(&handle);
            let worker = std::thread::Builder::new()
                .name("perde-tap".to_owned())
                .spawn(move || {
                    let mut buffer = vec![0u8; 65_535];
                    while let Some((packet, _)) = listener.recv(&mut buffer) {
                        hear(packet);
                    }
                })?;
            Ok(Self {
                handle,
                worker: Some(worker),
            })
        }
    }

    impl Drop for Tap {
        fn drop(&mut self) {
            self.handle.shutdown();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    pub struct WinCapture {
        outbound: Arc<SharedHandle>,
        inbound: Arc<SharedHandle>,
        worker: Option<JoinHandle<()>>,
        returner: Option<JoinHandle<()>>,
        injector: Option<tokio::task::JoinHandle<()>>,
        stopping: Arc<AtomicBool>,
    }

    impl WinCapture {
        pub fn start(
            bridge_port: u16,
            own: OwnLinks,
            ports: Arc<PortMap>,
            dns_tx: mpsc::Sender<DnsRequest>,
            mut inject_rx: mpsc::Receiver<crate::bridge::Injection>,
            health: Arc<TrafficHealth>,
        ) -> std::io::Result<Self> {
            let filter = super::outbound_filter(own);
            let outbound = Arc::new(SharedHandle::new(&filter)?);
            let inbound = Arc::new(SharedHandle::new(&return_filter(bridge_port))?);

            let mut capture = Self {
                outbound,
                inbound,
                worker: None,
                returner: None,
                injector: None,
                stopping: Arc::new(AtomicBool::new(false)),
            };
            let worker_out_health = Arc::clone(&health);
            let worker_out = Arc::clone(&capture.outbound);
            let worker_ports = Arc::clone(&ports);
            let worker_stopping = Arc::clone(&capture.stopping);
            let worker = std::thread::Builder::new()
                .name("perde-capture-out".to_owned())
                .spawn(move || {
                    let mut buffer = vec![0u8; 65_535];
                    while let Some((data, address)) = worker_out.recv(&mut buffer) {
                        let action = match data.first().copied().unwrap_or(0) >> 4 {
                            4 => handle_outbound_ipv4(data, bridge_port),
                            6 => handle_outbound_ipv6(data, bridge_port),
                            _ => None,
                        };
                        match action {
                            Some(Action::Tcp {
                                source_port,
                                target,
                            }) => {
                                let (ip, offset) = if data[0] >> 4 == 4 {
                                    (
                                        std::net::IpAddr::from(
                                            <[u8; 4]>::try_from(&data[12..16]).unwrap(),
                                        ),
                                        usize::from(data[0] & 15) * 4,
                                    )
                                } else {
                                    (
                                        std::net::IpAddr::from(
                                            <[u8; 16]>::try_from(&data[8..24]).unwrap(),
                                        ),
                                        40,
                                    )
                                };
                                let Some(port) =
                                    worker_ports.register((ip, source_port).into(), target)
                                else {
                                    continue;
                                };
                                if port != source_port {
                                    data[offset..offset + 2].copy_from_slice(&port.to_be_bytes());
                                    if ip.is_ipv4() {
                                        super::refresh_ipv4_and_transport(data, offset, 6);
                                    } else {
                                        super::refresh_ipv6_transport(data, 6);
                                    }
                                }
                                if worker_out.send(data, &address) {
                                    worker_out_health.record_tcp_ok();
                                } else {
                                    worker_out_health.record_tcp_error();
                                }
                            }
                            Some(Action::Dns(mut request)) => {
                                // SAFETY: a network-layer handle fills the Network arm.
                                let network = unsafe { address.union_field.Network };
                                request.interface = [network.interface_id, network.subinterface_id];
                                if dns_tx.try_send(request).is_err() {
                                    worker_out_health.record_dropped_dns();
                                }
                            }
                            // Unsupported IPv6 extension chains must not escape
                            // directly when the filter matched an in-scope flow.
                            None if data.first().is_some_and(|b| b >> 4 == 6)
                                && !address.loopback() =>
                            {
                                continue;
                            }
                            None => {
                                let _ = worker_out.send(data, &address);
                            }
                        }
                    }
                    if !worker_stopping.load(Ordering::Relaxed) {
                        worker_out_health.fail("capture worker stopped");
                    }
                })?;

            capture.worker = Some(worker);
            let worker_in_health = Arc::clone(&health);
            let worker_in = Arc::clone(&capture.inbound);
            let worker_ports = Arc::clone(&ports);
            let worker_in_stopping = Arc::clone(&capture.stopping);
            let returner = std::thread::Builder::new()
                .name("perde-capture-in".to_owned())
                .spawn(move || {
                    let mut buffer = vec![0u8; 65_535];
                    while let Some((data, address)) = worker_in.recv(&mut buffer) {
                        // Unhandled packets (for example injected DNS replies) pass through unchanged.
                        match data.first().copied().unwrap_or(0) >> 4 {
                            4 => {
                                let _ = handle_return_ipv4(data, bridge_port, &worker_ports);
                            }
                            6 => {
                                let _ = handle_return_ipv6(data, bridge_port, &worker_ports);
                            }
                            _ => {}
                        }
                        let mut inbound = address;
                        inbound.set_outbound(false);
                        if worker_in.send(data, &inbound) {
                            worker_in_health.record_tcp_ok();
                        } else {
                            worker_in_health.record_tcp_error();
                        }
                    }
                    if !worker_in_stopping.load(Ordering::Relaxed) {
                        worker_in_health.fail("return worker stopped");
                    }
                })?;

            capture.returner = Some(returner);
            let inject_out = Arc::clone(&capture.outbound);
            let inject_health = Arc::clone(&health);
            capture.injector = Some(
                tokio::runtime::Handle::try_current()
                    .map_err(std::io::Error::other)?
                    .spawn(async move {
                        while let Some(reply) = inject_rx.recv().await {
                            let mut address = Address::default();
                            address.set_outbound(false);
                            address.set_ipv6(reply.packet.first().is_some_and(|b| b >> 4 == 6));
                            // WinDivertSend uses the interface for inbound injection.
                            address.union_field.Network = sys::address::WINDIVERT_DATA_NETWORK {
                                interface_id: reply.interface[0],
                                subinterface_id: reply.interface[1],
                            };
                            if !inject_out.send(&reply.packet, &address) {
                                inject_health.record_tcp_error();
                            }
                        }
                    }),
            );
            Ok(capture)
        }

        pub fn is_finished(&self) -> bool {
            self.worker.as_ref().is_none_or(JoinHandle::is_finished)
                || self.returner.as_ref().is_none_or(JoinHandle::is_finished)
                || self
                    .injector
                    .as_ref()
                    .is_none_or(tokio::task::JoinHandle::is_finished)
        }

        pub fn stop(&mut self) {
            self.stopping.store(true, Ordering::Relaxed);
            if let Some(injector) = self.injector.take() {
                injector.abort();
            }
            self.outbound.shutdown();
            self.inbound.shutdown();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
            if let Some(returner) = self.returner.take() {
                let _ = returner.join();
            }
        }
    }
    impl Drop for WinCapture {
        fn drop(&mut self) {
            if self.worker.is_some() || self.returner.is_some() {
                self.stop();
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
                assert_eq!(target.ip, IpAddr::from([93, 184, 216, 34]));
                assert_eq!(target.port, 443);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(&packet[16..20], &[192, 168, 1, 50]);
        assert_eq!(u16::from_be_bytes([packet[22], packet[23]]), 18080);
        assert_eq!(checksum(&[&packet[..20]]), 0);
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
                ip: [93, 184, 216, 34].into(),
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
        assert_eq!(checksum(&[&reply[..20]]), 0);
    }

    #[test]
    fn outbound_filter_excludes_the_tunnel_port_only() {
        let own = |tunnel_port| OwnLinks {
            tunnel_port,
            standby: None,
        };
        assert_eq!(outbound_filter(own(0)), super::FILTER);
        let filter = outbound_filter(own(55555));
        assert!(filter.contains("and (udp or tcp.SrcPort != 55555)"));
        assert!(filter.starts_with(super::FILTER));
        assert!(!outbound_filter(own(0)).contains("SrcPort"));
    }

    #[cfg(windows)]
    #[link(name = "WinDivert")]
    unsafe extern "C" {
        fn WinDivertHelperEvalFilter(
            filter: *const std::ffi::c_char,
            packet: *const std::ffi::c_void,
            len: u32,
            address: *const std::ffi::c_void,
        ) -> i32;
    }

    /// What the driver itself would do with an outbound packet.
    #[cfg(windows)]
    fn captured(own: OwnLinks, packet: &[u8]) -> bool {
        let filter = std::ffi::CString::new(outbound_filter(own)).unwrap();
        // WINDIVERT_ADDRESS: an 8 byte time stamp, then the flags; bit 17 is outbound.
        let mut address = [0u64; 10];
        address[1] = 1 << 17 | u64::from(packet[0] >> 4 == 6) << 20;
        // SAFETY: filter is NUL-terminated, the address is 80 bytes, the length exact.
        let hit = unsafe {
            WinDivertHelperEvalFilter(
                filter.as_ptr(),
                packet.as_ptr().cast(),
                packet.len() as u32,
                address.as_ptr().cast(),
            )
        };
        if hit == 0 {
            let error = std::io::Error::last_os_error();
            assert_ne!(error.raw_os_error(), Some(87), "invalid filter or packet");
        }
        hit != 0
    }

    /// Port 50000 is the source port of the test packets.
    #[cfg(windows)]
    #[test]
    fn only_the_way_to_the_relay_is_free_for_a_standby_connection() {
        let v4 = |dest| tcp_syn_to(dest, 443);
        let mut v6 = vec![0u8; 40];
        v6[0] = 0x60;
        v6[4..6].copy_from_slice(&20u16.to_be_bytes());
        v6[6] = 6;
        v6[24..40].copy_from_slice(&"2001:db8::7".parse::<Ipv6Addr>().unwrap().octets());
        v6.extend_from_slice(&v4([1, 1, 1, 1])[20..]);
        let own = |standby: Option<(u16, &str)>| OwnLinks {
            tunnel_port: 40000,
            standby: standby.map(|(port, ip)| (port, ip.parse().unwrap())),
        };
        assert!(captured(own(None), &v4([192, 0, 2, 7])));
        assert!(captured(own(None), &v6));
        let relay4 = own(Some((50000, "192.0.2.7")));
        assert!(!captured(relay4, &v4([192, 0, 2, 7])));
        assert!(captured(relay4, &v4([192, 0, 2, 8])));
        assert!(captured(relay4, &v6));
        let relay6 = own(Some((50000, "2001:db8::7")));
        assert!(!captured(relay6, &v6));
        assert!(captured(relay6, &v4([192, 0, 2, 7])));
        assert!(captured(
            own(Some((50001, "192.0.2.7"))),
            &v4([192, 0, 2, 7])
        ));
        let using = OwnLinks {
            tunnel_port: 50000,
            standby: None,
        };
        assert!(!captured(using, &v4([192, 0, 2, 7])));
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
                assert_eq!(target.ip, IpAddr::from(dest));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(&packet[24..40], &packet[8..24]);
        assert_eq!(u16::from_be_bytes([packet[42], packet[43]]), 18080);

        let ports = PortMap::new();
        ports.insert(
            50000,
            Target {
                ip: dest.into(),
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
        assert!(return_filter(18080).contains("inbound"));
        assert!(return_filter(18080).contains("18080"));
        assert!(return_filter(52311).contains("tcp.SrcPort == 52311"));
    }
}
