//! Shared constants and tunnel framing for Perde.

pub mod crypto;
pub mod exchange;
pub mod flow;
pub mod frame;
pub mod mould;
pub mod origin;

/// Display name of the product.
pub const APP_NAME: &str = "Perde";

/// Version of the tunnel protocol between client and relay.
pub const PROTOCOL_VERSION: u16 = 2;

/// Last byte of the Challenge: the relay takes a nonce of the client into the
/// proof and the keys, so a replayed Challenge cannot repeat a key.
pub const HANDSHAKE_VERSION: u8 = 2;

/// First payload byte of AuthOk: the relay accepts Data before it has sent OpenOk
/// and understands Report frames. Older relays send an empty payload, older clients
/// ignore it. A peer sends Reports only after it knows the other side takes them:
/// the client from this byte, the relay from the client's first Report.
pub const FEATURES: u8 = 1;

/// Opening this name asks the relay how much of its monthly quota is used. It is no
/// name of the internet (RFC 2606).
pub const USAGE_HOST: &str = "usage.perde.invalid";

/// Default tunnel endpoint used by the client until the user changes it.
pub const DEFAULT_SERVER_URL: &str = "wss://perde.taylansoylu.tech/tunnel";

/// Maximum payload carried by one frame.
pub const MAX_PAYLOAD: usize = 65_536;

/// Maximum padding carried by one frame.
pub const MAX_PADDING: usize = 1_024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_are_stable() {
        assert_eq!(APP_NAME, "Perde");
        assert_eq!(PROTOCOL_VERSION, 2);
        assert!(DEFAULT_SERVER_URL.starts_with("wss://"));
        let payload = MAX_PAYLOAD;
        assert!(payload >= 32_768);
    }
}
