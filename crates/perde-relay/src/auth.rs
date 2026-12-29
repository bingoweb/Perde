//! Token proof for the tunnel handshake.

use hmac::{Hmac, KeyInit, Mac};
use rand::Rng;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Length of the challenge nonce in bytes.
pub const NONCE_LEN: usize = 32;

/// Generate a random challenge nonce.
#[must_use]
pub fn new_nonce() -> [u8; NONCE_LEN] {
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

/// Verify a client proof in constant time.
#[must_use]
pub fn verify(token: &str, nonce: &[u8], candidate: &[u8]) -> bool {
    let mut mac =
        HmacSha256::new_from_slice(token.as_bytes()).expect("HMAC accepts a key of any length");
    mac.update(nonce);
    mac.verify_slice(candidate).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_matches_itself_and_rejects_others() {
        let nonce = new_nonce();
        let proof = proof("secret-token", &nonce);
        assert_eq!(proof.len(), 32);
        assert!(verify("secret-token", &nonce, &proof));
        assert!(!verify("other-token", &nonce, &proof));
        assert!(!verify("secret-token", &new_nonce(), &proof));
        assert!(!verify("secret-token", &nonce, &proof[..31]));
    }

    #[test]
    fn nonces_are_random() {
        let first = new_nonce();
        let second = new_nonce();
        assert_ne!(first, second);
        assert_ne!(first, [0u8; NONCE_LEN]);
    }
}
