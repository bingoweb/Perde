//! Shared constants and tunnel framing for Perde.

pub mod crypto;
pub mod frame;

/// Display name of the product.
pub const APP_NAME: &str = "Perde";

/// Version of the tunnel protocol between client and relay.
pub const PROTOCOL_VERSION: u16 = 1;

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
        assert_eq!(PROTOCOL_VERSION, 1);
        assert!(DEFAULT_SERVER_URL.starts_with("wss://"));
        let payload = MAX_PAYLOAD;
        assert!(payload >= 32_768);
    }
}
