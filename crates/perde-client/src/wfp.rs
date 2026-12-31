//! Outbound filters in the Windows Filtering Platform.
//!
//! Perde's filters live in a sublayer of their own. A block there is final, so the
//! allow rules other programs keep in Windows Firewall cannot open a way around it,
//! and Windows Firewall itself is never changed: there is nothing to restore.
//! The filters survive the client (a crash must not open the way) but not a reboot.

#![cfg_attr(not(windows), allow(dead_code))]

use crate::killswitch::Policy;

/// Traffic a filter applies to, for IPv4 and IPv6 alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Match {
    /// The Perde executable, which has to reach the relay.
    Perde,
    Loopback,
    /// UDP to one remote port.
    Udp(u16),
    /// IPv6 router and neighbour discovery, without which IPv6 stops working.
    NeighbourDiscovery,
    Everything,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Filter {
    permit: bool,
    what: Match,
    /// The highest matching weight decides.
    weight: u8,
}

const fn permit(what: Match, weight: u8) -> Filter {
    Filter {
        permit: true,
        what,
        weight,
    }
}

const fn block(what: Match, weight: u8) -> Filter {
    Filter {
        permit: false,
        what,
        weight,
    }
}

const NDP_FIRST: u16 = 133;
const NDP_LAST: u16 = 137;

fn filters(policy: Policy) -> &'static [Filter] {
    match policy {
        Policy::Open => &[],
        // HTTP/3 cannot be carried by the tunnel; browsers fall back to TCP.
        Policy::Tunnel => const { &[permit(Match::Loopback, 14), block(Match::Udp(443), 1)] },
        Policy::Block => {
            const {
                &[
                    permit(Match::Perde, 15),
                    permit(Match::Loopback, 14),
                    // DHCP and DHCPv6 keep the network connection itself alive.
                    permit(Match::Udp(67), 13),
                    permit(Match::Udp(547), 13),
                    permit(Match::NeighbourDiscovery, 13),
                    block(Match::Everything, 0),
                ]
            }
        }
    }
}

/// Replace Perde's filters with those of `policy` in one step.
#[cfg(windows)]
pub fn apply(policy: Policy) -> std::io::Result<()> {
    platform::replace(filters(policy), true)
}

#[cfg(not(windows))]
pub fn apply(_policy: Policy) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

#[cfg(windows)]
mod platform {
    use super::{Filter, Match, NDP_FIRST, NDP_LAST};
    use std::io::{Error, Result};
    use std::mem::zeroed;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{
        FWP_E_ALREADY_EXISTS, FWP_E_FILTER_NOT_FOUND, FWP_E_SUBLAYER_NOT_FOUND, HANDLE,
    };
    use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::{
        FWP_ACTION_BLOCK, FWP_ACTION_PERMIT, FWP_ACTION_TYPE, FWP_BYTE_BLOB, FWP_BYTE_BLOB_TYPE,
        FWP_CONDITION_FLAG_IS_LOOPBACK, FWP_CONDITION_VALUE0, FWP_CONDITION_VALUE0_0,
        FWP_MATCH_EQUAL, FWP_MATCH_FLAGS_ALL_SET, FWP_UINT8, FWP_UINT16, FWP_UINT32,
        FWPM_CONDITION_ALE_APP_ID, FWPM_CONDITION_FLAGS, FWPM_CONDITION_IP_LOCAL_PORT,
        FWPM_CONDITION_IP_PROTOCOL, FWPM_CONDITION_IP_REMOTE_PORT, FWPM_FILTER_CONDITION0,
        FWPM_FILTER0, FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        FWPM_SESSION0, FWPM_SUBLAYER0, FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0,
        FwpmFilterDeleteByKey0, FwpmFreeMemory0, FwpmGetAppIdFromFileName0, FwpmSubLayerAdd0,
        FwpmSubLayerDeleteByKey0, FwpmTransactionAbort0, FwpmTransactionBegin0,
        FwpmTransactionCommit0,
    };
    use windows_sys::core::GUID;

    const SUBLAYER: GUID = GUID::from_u128(0x5c1e_7a40_9b2d_4f63_a8d1_3e70_6b94_c200);
    /// Every filter has a fixed key: this value plus its position.
    const FIRST_FILTER: u128 = 0x5c1e_7a40_9b2d_4f63_a8d1_3e70_6b94_c300;
    /// Upper bound of keys ever used; all of them are cleared before a change.
    const MAX_FILTERS: usize = 32;
    const RPC_C_AUTHN_DEFAULT: u32 = u32::MAX;
    const LOCK_TIMEOUT_MS: u32 = 5000;

    const UDP: u8 = 17;
    const ICMPV6: u8 = 58;

    fn check(code: u32) -> Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(Error::from_raw_os_error(code.cast_signed()))
        }
    }

    fn check_or(code: u32, tolerated: i32) -> Result<()> {
        if code.cast_signed() == tolerated {
            Ok(())
        } else {
            check(code)
        }
    }

    struct Engine(HANDLE);

    impl Drop for Engine {
        fn drop(&mut self) {
            // SAFETY: this value owns the handle; an open transaction is aborted.
            unsafe {
                FwpmEngineClose0(self.0);
            }
        }
    }

    /// Application id of this executable, freed with `FwpmFreeMemory0`.
    struct AppId(*mut FWP_BYTE_BLOB);

    impl AppId {
        fn current() -> Result<Self> {
            let path: Vec<u16> = std::env::current_exe()?
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut blob = null_mut();
            // SAFETY: path is NUL-terminated; blob receives an owned allocation.
            check(unsafe { FwpmGetAppIdFromFileName0(path.as_ptr(), &raw mut blob) })?;
            Ok(Self(blob))
        }
    }

    impl Drop for AppId {
        fn drop(&mut self) {
            // SAFETY: allocated by FwpmGetAppIdFromFileName0 and freed once.
            unsafe {
                FwpmFreeMemory0((&raw mut self.0).cast());
            }
        }
    }

    fn condition(
        field: GUID,
        how: i32,
        kind: i32,
        value: FWP_CONDITION_VALUE0_0,
    ) -> FWPM_FILTER_CONDITION0 {
        FWPM_FILTER_CONDITION0 {
            fieldKey: field,
            matchType: how,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: kind,
                Anonymous: value,
            },
        }
    }

    fn protocol(number: u8) -> FWPM_FILTER_CONDITION0 {
        condition(
            FWPM_CONDITION_IP_PROTOCOL,
            FWP_MATCH_EQUAL,
            FWP_UINT8,
            FWP_CONDITION_VALUE0_0 { uint8: number },
        )
    }

    fn port(field: GUID, number: u16) -> FWPM_FILTER_CONDITION0 {
        condition(
            field,
            FWP_MATCH_EQUAL,
            FWP_UINT16,
            FWP_CONDITION_VALUE0_0 { uint16: number },
        )
    }

    /// Conditions of one filter. Those on different fields must all hold; several
    /// on the same field are alternatives.
    fn conditions(what: Match, app: *mut FWP_BYTE_BLOB) -> Vec<FWPM_FILTER_CONDITION0> {
        match what {
            Match::Everything => Vec::new(),
            Match::Perde => vec![condition(
                FWPM_CONDITION_ALE_APP_ID,
                FWP_MATCH_EQUAL,
                FWP_BYTE_BLOB_TYPE,
                FWP_CONDITION_VALUE0_0 { byteBlob: app },
            )],
            Match::Loopback => vec![condition(
                FWPM_CONDITION_FLAGS,
                FWP_MATCH_FLAGS_ALL_SET,
                FWP_UINT32,
                FWP_CONDITION_VALUE0_0 {
                    uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                },
            )],
            Match::Udp(number) => {
                vec![protocol(UDP), port(FWPM_CONDITION_IP_REMOTE_PORT, number)]
            }
            // For ICMP the platform keeps the message type in the local port field.
            Match::NeighbourDiscovery => std::iter::once(protocol(ICMPV6))
                .chain((NDP_FIRST..=NDP_LAST).map(|kind| port(FWPM_CONDITION_IP_LOCAL_PORT, kind)))
                .collect(),
        }
    }

    fn action(filter: Filter) -> FWP_ACTION_TYPE {
        if filter.permit {
            FWP_ACTION_PERMIT
        } else {
            FWP_ACTION_BLOCK
        }
    }

    /// Swap all filters inside one transaction, so there is no moment without
    /// protection. With `commit` false everything is checked and thrown away.
    pub fn replace(filters: &[Filter], commit: bool) -> Result<()> {
        // Opening the way must not depend on the program file.
        let app = if filters.is_empty() {
            None
        } else {
            Some(AppId::current()?)
        };
        let app_id = app.as_ref().map_or(null_mut(), |app| app.0);
        let mut name: Vec<u16> = "Perde\0".encode_utf16().collect();
        // SAFETY: all structures are plain data for which zero is valid; every
        // pointer handed over (name, conditions, app id) outlives its call.
        unsafe {
            let mut session: FWPM_SESSION0 = zeroed();
            session.txnWaitTimeoutInMSec = LOCK_TIMEOUT_MS;
            let mut handle: HANDLE = null_mut();
            check(FwpmEngineOpen0(
                null(),
                RPC_C_AUTHN_DEFAULT,
                null(),
                &raw const session,
                &raw mut handle,
            ))?;
            let engine = Engine(handle);
            check(FwpmTransactionBegin0(engine.0, 0))?;

            let mut sublayer: FWPM_SUBLAYER0 = zeroed();
            sublayer.subLayerKey = SUBLAYER;
            sublayer.displayData.name = name.as_mut_ptr();
            sublayer.weight = u16::MAX;
            for index in 0..MAX_FILTERS {
                let key = GUID::from_u128(FIRST_FILTER + index as u128);
                check_or(
                    FwpmFilterDeleteByKey0(engine.0, &raw const key),
                    FWP_E_FILTER_NOT_FOUND,
                )?;
            }
            if filters.is_empty() {
                check_or(
                    FwpmSubLayerDeleteByKey0(engine.0, &raw const sublayer.subLayerKey),
                    FWP_E_SUBLAYER_NOT_FOUND,
                )?;
            } else {
                check_or(
                    FwpmSubLayerAdd0(engine.0, &raw const sublayer, null_mut()),
                    FWP_E_ALREADY_EXISTS,
                )?;
            }

            let layers = [
                FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                FWPM_LAYER_ALE_AUTH_CONNECT_V6,
            ];
            let pairs = filters
                .iter()
                .flat_map(|filter| layers.map(|layer| (filter, layer)));
            for (index, (filter, layer)) in pairs.enumerate() {
                if index >= MAX_FILTERS {
                    return Err(Error::other("too many filters"));
                }
                let mut conditions = conditions(filter.what, app_id);
                let mut entry: FWPM_FILTER0 = zeroed();
                entry.filterKey = GUID::from_u128(FIRST_FILTER + index as u128);
                entry.displayData.name = name.as_mut_ptr();
                entry.layerKey = layer;
                entry.subLayerKey = SUBLAYER;
                entry.weight.r#type = FWP_UINT8;
                entry.weight.Anonymous.uint8 = filter.weight;
                entry.numFilterConditions = conditions.len() as u32;
                entry.filterCondition = conditions.as_mut_ptr();
                entry.action.r#type = action(*filter);
                check(FwpmFilterAdd0(
                    engine.0,
                    &raw const entry,
                    null_mut(),
                    null_mut(),
                ))?;
            }
            if commit {
                check(FwpmTransactionCommit0(engine.0))
            } else {
                check(FwpmTransactionAbort0(engine.0))
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::{block, permit};
        use super::*;

        /// Field (first part of its GUID), comparison and number of every condition. The numbers are read
        /// through the member the declared type names.
        fn described(what: Match) -> Vec<(u32, i32, u64)> {
            conditions(what, std::ptr::without_provenance_mut(77))
                .iter()
                .map(|entry| {
                    let value = &entry.conditionValue;
                    // SAFETY: the type tag says which member is set.
                    let number = unsafe {
                        match value.r#type {
                            FWP_UINT8 => u64::from(value.Anonymous.uint8),
                            FWP_UINT16 => u64::from(value.Anonymous.uint16),
                            FWP_UINT32 => u64::from(value.Anonymous.uint32),
                            FWP_BYTE_BLOB_TYPE => value.Anonymous.byteBlob.addr() as u64,
                            other => panic!("unexpected type {other}"),
                        }
                    };
                    (entry.fieldKey.data1, entry.matchType, number)
                })
                .collect()
        }

        #[test]
        fn each_filter_names_the_right_field() {
            let equal = |field: GUID, number| (field.data1, FWP_MATCH_EQUAL, number);
            assert_eq!(
                described(Match::Perde),
                [equal(FWPM_CONDITION_ALE_APP_ID, 77)]
            );
            assert_eq!(
                described(Match::Loopback),
                [(FWPM_CONDITION_FLAGS.data1, FWP_MATCH_FLAGS_ALL_SET, 1)]
            );
            assert_eq!(
                described(Match::Udp(443)),
                [
                    equal(FWPM_CONDITION_IP_PROTOCOL, 17),
                    equal(FWPM_CONDITION_IP_REMOTE_PORT, 443)
                ]
            );
            let discovery = described(Match::NeighbourDiscovery);
            assert_eq!(discovery[0], equal(FWPM_CONDITION_IP_PROTOCOL, 58));
            let kinds: Vec<_> = (133..=137)
                .map(|kind| equal(FWPM_CONDITION_IP_LOCAL_PORT, kind))
                .collect();
            assert_eq!(discovery[1..], kinds);
            assert!(described(Match::Everything).is_empty());
            assert_eq!(action(permit(Match::Everything, 0)), FWP_ACTION_PERMIT);
            assert_eq!(action(block(Match::Everything, 0)), FWP_ACTION_BLOCK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Default)]
    struct Packet {
        perde: bool,
        loopback: bool,
        udp: bool,
        port: u16,
        icmpv6: Option<u16>,
    }

    fn matches(what: Match, packet: Packet) -> bool {
        match what {
            Match::Perde => packet.perde,
            Match::Loopback => packet.loopback,
            Match::Udp(port) => packet.udp && packet.port == port,
            Match::NeighbourDiscovery => packet
                .icmpv6
                .is_some_and(|kind| (NDP_FIRST..=NDP_LAST).contains(&kind)),
            Match::Everything => true,
        }
    }

    /// What Windows decides: the matching filter with the highest weight.
    fn allowed(policy: Policy, packet: Packet) -> bool {
        filters(policy)
            .iter()
            .filter(|filter| matches(filter.what, packet))
            .max_by_key(|filter| filter.weight)
            .is_none_or(|filter| filter.permit)
    }

    fn tcp(port: u16) -> Packet {
        Packet {
            port,
            ..Packet::default()
        }
    }

    fn udp(port: u16) -> Packet {
        Packet {
            udp: true,
            ..tcp(port)
        }
    }

    #[test]
    fn block_stops_web_and_dns_of_every_other_program() {
        for packet in [tcp(80), tcp(443), udp(443), udp(53), tcp(53), udp(3478)] {
            assert!(!allowed(Policy::Block, packet));
            assert!(allowed(
                Policy::Block,
                Packet {
                    perde: true,
                    ..packet
                }
            ));
            assert!(allowed(
                Policy::Block,
                Packet {
                    loopback: true,
                    ..packet
                }
            ));
        }
    }

    #[test]
    fn block_keeps_the_network_connection_alive() {
        assert!(allowed(Policy::Block, udp(67)));
        assert!(allowed(Policy::Block, udp(547)));
        for (kind, expected) in [(133, true), (135, true), (137, true), (128, false)] {
            let packet = Packet {
                icmpv6: Some(kind),
                ..Packet::default()
            };
            assert_eq!(allowed(Policy::Block, packet), expected);
        }
    }

    #[test]
    fn tunnel_stops_only_http3_and_open_stops_nothing() {
        assert!(!allowed(Policy::Tunnel, udp(443)));
        for packet in [tcp(443), udp(53), udp(3478)] {
            assert!(allowed(Policy::Tunnel, packet));
        }
        assert!(allowed(Policy::Open, udp(443)));
    }

    /// Windows itself checks every filter; the transaction is then thrown away.
    /// Needs administrator rights, which the CI machine has.
    #[cfg(windows)]
    #[test]
    fn windows_accepts_every_filter() {
        if !crate::elevation::is_admin() {
            println!("needs administrator rights: checked in CI");
            return;
        }
        for policy in [Policy::Block, Policy::Tunnel, Policy::Open] {
            platform::replace(filters(policy), false).expect("filters accepted");
        }
        // On the throwaway CI machine also for real: set, set again, remove twice.
        if std::env::var_os("CI").is_some() {
            for policy in [Policy::Tunnel, Policy::Tunnel, Policy::Open, Policy::Open] {
                apply(policy).expect("filters applied");
            }
        }
    }
}
