//! One-time keys of a session (docs/adr/0016).
//!
//! Both sides make a key pair for one connection and forget it right after. What the
//! token alone protected could be opened later by whoever had recorded it and came by
//! the token; what these keys protect cannot. X25519 and ML-KEM-768 are used together:
//! the secret holds as long as one of them does, also against a quantum computer.
//!
//! The token still says who is who. Each side proves with it that the share the other
//! one received is its own, so the party that ends the outer TLS cannot put itself in
//! between.
//!
//! ```text
//! relay  -> client  Challenge: nonce (32) | version (1)
//! client -> relay   Auth:      proof (32) | nonce (32) | client share
//! relay  -> client  AuthOk:    features (1) | relay share | proof (32)
//! ```

use crate::crypto::{HmacSha256, SessionCipher};
use aws_lc_rs::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use aws_lc_rs::kem::{DecapsulationKey, EncapsulationKey, ML_KEM_768};
use aws_lc_rs::rand::SystemRandom;
use hmac::{KeyInit, Mac};

pub const NONCE_LEN: usize = 32;
pub const PROOF_LEN: usize = 32;
const X25519_LEN: usize = 32;
const SECRET_LEN: usize = 32;
/// X25519 public key and ML-KEM-768 encapsulation key.
pub const CLIENT_SHARE_LEN: usize = X25519_LEN + 1184;
/// X25519 public key and ML-KEM-768 ciphertext.
pub const RELAY_SHARE_LEN: usize = X25519_LEN + 1088;
/// Payload of an Auth frame that offers one-time keys; older clients send less.
pub const AUTH_LEN: usize = PROOF_LEN + NONCE_LEN + CLIENT_SHARE_LEN;
/// What follows the features byte in the AuthOk that answers such an Auth.
pub const ANSWER_LEN: usize = RELAY_SHARE_LEN + PROOF_LEN;

const CLIENT_PROOF: &[u8] = b"perde-v3 client proof";
const RELAY_PROOF: &[u8] = b"perde-v3 relay proof";

fn mac(token: &str, label: &[u8], parts: &[&[u8]]) -> HmacSha256 {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(token.as_bytes())
        .expect("HMAC accepts a key of any length");
    mac.update(label);
    for part in parts {
        mac.update(part);
    }
    mac
}

fn proof(token: &str, label: &[u8], parts: &[&[u8]]) -> [u8; PROOF_LEN] {
    mac(token, label, parts).finalize().into_bytes().into()
}

/// The two shared secrets, one after the other.
struct Secrets(zeroize::Zeroizing<[u8; 2 * SECRET_LEN]>);

impl Secrets {
    fn new(own: EphemeralPrivateKey, peer: &[u8], post_quantum: &[u8]) -> Option<Self> {
        let mut both = zeroize::Zeroizing::new([0; 2 * SECRET_LEN]);
        let (first, second) = both.split_at_mut(SECRET_LEN);
        if post_quantum.len() != SECRET_LEN {
            return None;
        }
        first.copy_from_slice(post_quantum);
        // Refuses a public key that leads to an all-zero secret.
        agreement::agree_ephemeral(own, UnparsedPublicKey::new(&X25519, peer), (), |secret| {
            second.copy_from_slice(secret);
            Ok(())
        })
        .ok()?;
        Some(Self(both))
    }
}

fn x25519_pair() -> Option<(EphemeralPrivateKey, [u8; X25519_LEN])> {
    let private = EphemeralPrivateKey::generate(&X25519, &SystemRandom::new()).ok()?;
    let public = private.compute_public_key().ok()?;
    Some((private, public.as_ref().try_into().ok()?))
}

/// The client's side between its Auth and the relay's answer.
pub struct Offer {
    x25519: EphemeralPrivateKey,
    ml_kem: DecapsulationKey,
    /// Everything both sides have said so far.
    said: Vec<u8>,
    auth: Vec<u8>,
}

impl Offer {
    /// Answer a Challenge. None only when the system gives no random numbers.
    #[must_use]
    pub fn new(token: &str, challenge: &[u8]) -> Option<Self> {
        let (x25519, public) = x25519_pair()?;
        let ml_kem = DecapsulationKey::generate(&ML_KEM_768).ok()?;
        let encapsulation = ml_kem.encapsulation_key().ok()?.key_bytes().ok()?;
        let nonce: [u8; NONCE_LEN] = rand::random();
        let said = [challenge, &nonce, &public, encapsulation.as_ref()].concat();
        let proof = proof(token, CLIENT_PROOF, &[&said]);
        let auth = [&proof, &said[challenge.len()..]].concat();
        debug_assert_eq!(auth.len(), AUTH_LEN);
        Some(Self {
            x25519,
            ml_kem,
            said,
            auth,
        })
    }

    /// Payload of the Auth frame.
    #[must_use]
    pub fn auth(&self) -> &[u8] {
        &self.auth
    }

    /// Take the relay's answer. None when it does not come from a relay that knows the
    /// token; the one-time keys are gone either way.
    #[must_use]
    pub fn finish(self, token: &str, answer: &[u8]) -> Option<SessionCipher> {
        let (share, proven) = answer.split_last_chunk::<PROOF_LEN>()?;
        if share.len() != RELAY_SHARE_LEN {
            return None;
        }
        mac(token, RELAY_PROOF, &[&self.said, share])
            .verify_slice(proven)
            .ok()?;
        let (peer, ciphertext) = share.split_at(X25519_LEN);
        let post_quantum = self.ml_kem.decapsulate(ciphertext.into()).ok()?;
        let secrets = Secrets::new(self.x25519, peer, post_quantum.as_ref())?;
        let said = [self.said.as_slice(), share].concat();
        Some(SessionCipher::one_time_client(token, &secrets.0, &said))
    }
}

/// The relay's side: check the client's Auth and answer it. Gives back the session and
/// the bytes that follow the features byte in AuthOk.
#[must_use]
pub fn accept(token: &str, challenge: &[u8], auth: &[u8]) -> Option<(SessionCipher, Vec<u8>)> {
    if auth.len() != AUTH_LEN {
        return None;
    }
    let (proven, rest) = auth.split_at(PROOF_LEN);
    let mut said = [challenge, rest].concat();
    // First of all: a stranger gets no work out of the relay.
    mac(token, CLIENT_PROOF, &[&said])
        .verify_slice(proven)
        .ok()?;
    let (peer, encapsulation) = rest[NONCE_LEN..].split_at(X25519_LEN);
    let (ciphertext, post_quantum) = EncapsulationKey::new(&ML_KEM_768, encapsulation)
        .ok()?
        .encapsulate()
        .ok()?;
    let (own, public) = x25519_pair()?;
    let secrets = Secrets::new(own, peer, post_quantum.as_ref())?;
    let share = [&public, ciphertext.as_ref()].concat();
    let answer = [
        share.as_slice(),
        &proof(token, RELAY_PROOF, &[&said, &share]),
    ]
    .concat();
    said.extend_from_slice(&share);
    Some((
        SessionCipher::one_time_server(token, &secrets.0, &said),
        answer,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Frame, FrameKind};

    const CHALLENGE: [u8; 33] = [7; 33];

    fn session() -> (SessionCipher, SessionCipher) {
        let offer = Offer::new("tok", &CHALLENGE).expect("offer");
        let (relay, answer) = accept("tok", &CHALLENGE, offer.auth()).expect("accepted");
        assert_eq!(answer.len(), ANSWER_LEN);
        (offer.finish("tok", &answer).expect("finished"), relay)
    }

    fn data(text: &[u8]) -> Frame {
        Frame::new(FrameKind::Data, 1, text.to_vec())
    }

    #[test]
    fn both_sides_reach_the_same_keys() {
        let (mut client, mut relay) = session();
        let sealed = client.seal(&data(b"there")).unwrap();
        assert_eq!(relay.open(&sealed).unwrap().payload, b"there");
        let sealed = relay.seal(&data(b"back")).unwrap();
        assert_eq!(client.open(&sealed).unwrap().payload, b"back");
    }

    /// The point of it all: everything that was sent, and the token, are not enough.
    #[test]
    fn the_token_and_the_recording_do_not_open_a_session() {
        let offer = Offer::new("tok", &CHALLENGE).unwrap();
        let auth = offer.auth().to_vec();
        let (_, answer) = accept("tok", &CHALLENGE, &auth).unwrap();
        let mut client = offer.finish("tok", &answer).unwrap();
        let sealed = client.seal(&data(b"secret")).unwrap();
        let said = [
            CHALLENGE.as_slice(),
            &auth[PROOF_LEN..],
            &answer[..RELAY_SHARE_LEN],
        ]
        .concat();
        let mut guesses = [
            SessionCipher::server("tok", &said),
            SessionCipher::server("tok", &said[..65]),
            SessionCipher::one_time_server("tok", &[0; 64], &said),
            // The same words said again to the relay lead to other keys.
            accept("tok", &CHALLENGE, &auth).unwrap().0,
        ];
        for guess in &mut guesses {
            assert!(guess.open(&sealed).is_err());
        }
    }

    #[test]
    fn every_changed_byte_is_noticed() {
        let offer = Offer::new("tok", &CHALLENGE).unwrap();
        let auth = offer.auth().to_vec();
        for at in [0, 31, 32, 63, 64, 95, 96, AUTH_LEN - 1] {
            let mut changed = auth.clone();
            changed[at] ^= 1;
            assert!(accept("tok", &CHALLENGE, &changed).is_none(), "{at}");
        }
        for (token, challenge) in [("other", CHALLENGE), ("tok", [8; 33])] {
            assert!(accept(token, &challenge, &auth).is_none());
        }
        for at in [0, 31, 32, RELAY_SHARE_LEN - 1, ANSWER_LEN - 1] {
            let offer = Offer::new("tok", &CHALLENGE).unwrap();
            let (_, mut answer) = accept("tok", &CHALLENGE, offer.auth()).unwrap();
            answer[at] ^= 1;
            assert!(offer.finish("tok", &answer).is_none(), "{at}");
        }
    }

    #[test]
    fn wrong_lengths_and_other_tokens_are_refused() {
        let offer = Offer::new("tok", &CHALLENGE).unwrap();
        let auth = offer.auth().to_vec();
        for length in [0, 32, 64, AUTH_LEN - 1] {
            assert!(accept("tok", &CHALLENGE, &auth[..length]).is_none());
        }
        let (_, answer) = accept("tok", &CHALLENGE, &auth).unwrap();
        assert!(offer.finish("other", &answer).is_none());
        for length in [0, 31, 32, ANSWER_LEN - 1] {
            let offer = Offer::new("tok", &CHALLENGE).unwrap();
            assert!(offer.finish("tok", &answer[..length]).is_none());
        }
    }

    /// A share that would make the secret known to everyone, even with a valid proof.
    #[test]
    fn a_share_without_a_secret_is_refused() {
        let offer = Offer::new("tok", &CHALLENGE).unwrap();
        let mut rest = offer.auth()[PROOF_LEN..].to_vec();
        rest[NONCE_LEN..NONCE_LEN + X25519_LEN].fill(0);
        let said = [CHALLENGE.as_slice(), &rest].concat();
        let auth = [proof("tok", CLIENT_PROOF, &[&said]).as_slice(), &rest].concat();
        assert!(accept("tok", &CHALLENGE, &auth).is_none());
    }
}
