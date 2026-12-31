//! Token proof for the tunnel handshake.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Length of the relay's challenge and of the client's own nonce.
pub const NONCE_LEN: usize = 32;

/// A nonce nobody can predict.
#[must_use]
pub fn new_nonce() -> [u8; NONCE_LEN] {
    use rand::Rng;
    let mut nonce = [0u8; NONCE_LEN];
    rand::rng().fill_bytes(&mut nonce);
    nonce
}

/// Compute the client proof: HMAC-SHA256 with the token as key and the nonce as message.
#[must_use]
pub fn proof(token: &str, nonce: &[u8]) -> Vec<u8> {
    let mut mac =
        HmacSha256::new_from_slice(token.as_bytes()).expect("HMAC accepts a key of any length");
    mac.update(nonce);
    mac.finalize().into_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_is_deterministic_and_keyed() {
        let nonce = [7u8; 32];
        let first = proof("token", &nonce);
        assert_eq!(first, proof("token", &nonce));
        assert_ne!(first, proof("other", &nonce));
        assert_eq!(first.len(), 32);
    }
}
