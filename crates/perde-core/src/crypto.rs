//! End-to-end encryption of tunnel frames.
//!
//! The outer TLS connection ends at Cloudflare; this layer gives the client and
//! the relay a shared secret known only to them (derived from the tunnel token
//! and the handshake nonce), so the proxy and the network path see only
//! ciphertext. Every payload is sealed with ChaCha20-Poly1305, the 12-byte frame
//! header is authenticated as associated data, and a direction-specific counter
//! is used once per frame (replay or reordering breaks decryption).
//!
//! Sessions with one-time keys (`exchange.rs`) also turn each key forward as they go:
//! whoever takes the running program's keys cannot open what was sent before.

use crate::frame::{Frame, FrameError, HEADER_LEN, Wire};
use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::aead::inout::InOutBuf;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(crate) type HmacSha256 = Hmac<Sha256>;

/// Length of the Poly1305 authentication tag appended to every sealed payload.
pub const TAG_LEN: usize = 16;
const KEY_LEN: usize = 32;
const INFO_CLIENT_TO_SERVER: &[u8] = b"perde-e2e-v1 c2s";
const INFO_SERVER_TO_CLIENT: &[u8] = b"perde-e2e-v1 s2c";
const INFO_ONE_TIME_C2S: &[u8] = b"perde-e2e-v3 c2s";
const INFO_ONE_TIME_S2C: &[u8] = b"perde-e2e-v3 s2c";
const INFO_NEXT: &[u8] = b"perde-e2e-v3 next";
/// Frames sealed with one key before it is turned forward.
const TURN_EVERY: u64 = 4_096;

/// Error returned when a frame cannot be sealed or opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptoError {
    Frame(FrameError),
    Rejected,
    CounterOverflow,
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frame(err) => write!(f, "frame error: {err}"),
            Self::Rejected => write!(f, "frame authentication failed"),
            Self::CounterOverflow => write!(f, "frame counter exhausted"),
        }
    }
}

impl std::error::Error for CryptoError {}

impl From<FrameError> for CryptoError {
    fn from(value: FrameError) -> Self {
        Self::Frame(value)
    }
}

fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(salt).expect("HMAC accepts any key");
    mac.update(ikm);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

fn hkdf_expand(prk: &[u8; 32], info: &[u8]) -> [u8; KEY_LEN] {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(prk).expect("HMAC accepts any key");
    mac.update(info);
    mac.update(&[1u8]);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; KEY_LEN];
    out.copy_from_slice(&bytes);
    out
}

/// Derive the client-to-server and server-to-client keys from the token and nonce.
fn derive_keys(token: &str, nonce: &[u8]) -> ([u8; KEY_LEN], [u8; KEY_LEN]) {
    let prk = hkdf_extract(nonce, token.as_bytes());
    let c2s = hkdf_expand(&prk, INFO_CLIENT_TO_SERVER);
    let s2c = hkdf_expand(&prk, INFO_SERVER_TO_CLIENT);
    (c2s, s2c)
}

/// The key of one direction and the number of frames it has seen.
struct Direction {
    cipher: ChaCha20Poly1305,
    counter: u64,
    /// Kept only by a session whose keys are turned forward.
    key: Option<Zeroizing<[u8; KEY_LEN]>>,
}

impl Direction {
    fn new(key: [u8; KEY_LEN], turns: bool) -> Self {
        let key = Zeroizing::new(key);
        Self {
            cipher: ChaCha20Poly1305::new((&*key).into()),
            counter: 0,
            key: turns.then_some(key),
        }
    }

    /// Count the frame just done. Both sides turn the key after the same one.
    fn advance(&mut self) -> Result<(), CryptoError> {
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or(CryptoError::CounterOverflow)?;
        if let Some(key) = &mut self.key
            && self.counter.is_multiple_of(TURN_EVERY)
        {
            // There is no way back from the next key to this one.
            *key = Zeroizing::new(hkdf_expand(key, INFO_NEXT));
            self.cipher = ChaCha20Poly1305::new((&**key).into());
        }
        Ok(())
    }
}

fn nonce_bytes(counter: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&counter.to_be_bytes());
    nonce
}

/// One direction-pair of keys and counters for an authenticated tunnel session.
pub struct SessionCipher {
    sealer: Sealer,
    opener: Opener,
}

impl SessionCipher {
    /// Client side: sends with the c2s key, receives with the s2c key.
    #[must_use]
    pub fn client(token: &str, nonce: &[u8]) -> Self {
        let (c2s, s2c) = derive_keys(token, nonce);
        Self::from_keys(c2s, s2c, false)
    }

    /// Relay side: sends with the s2c key, receives with the c2s key.
    #[must_use]
    pub fn server(token: &str, nonce: &[u8]) -> Self {
        let (c2s, s2c) = derive_keys(token, nonce);
        Self::from_keys(s2c, c2s, false)
    }

    /// Keys from the secrets of this connection alone, bound to the token and to
    /// everything both sides said.
    fn one_time(token: &str, secrets: &[u8; 64], said: &[u8]) -> ([u8; KEY_LEN], [u8; KEY_LEN]) {
        let input = Zeroizing::new([secrets, token.as_bytes()].concat());
        let prk = Zeroizing::new(hkdf_extract(&Sha256::digest(said), &input));
        (
            hkdf_expand(&prk, INFO_ONE_TIME_C2S),
            hkdf_expand(&prk, INFO_ONE_TIME_S2C),
        )
    }

    pub(crate) fn one_time_client(token: &str, secrets: &[u8; 64], said: &[u8]) -> Self {
        let (c2s, s2c) = Self::one_time(token, secrets, said);
        Self::from_keys(c2s, s2c, true)
    }

    pub(crate) fn one_time_server(token: &str, secrets: &[u8; 64], said: &[u8]) -> Self {
        let (c2s, s2c) = Self::one_time(token, secrets, said);
        Self::from_keys(s2c, c2s, true)
    }

    fn from_keys(send: [u8; KEY_LEN], receive: [u8; KEY_LEN], turns: bool) -> Self {
        Self {
            sealer: Sealer(Direction::new(send, turns)),
            opener: Opener(Direction::new(receive, turns)),
        }
    }

    /// Seal one frame to the other side.
    pub fn seal(&mut self, frame: &Frame) -> Result<Vec<u8>, CryptoError> {
        self.sealer.seal(frame)
    }

    /// Open one sealed frame from its wire bytes.
    pub fn open(&mut self, bytes: &[u8]) -> Result<Frame, CryptoError> {
        self.opener.open(bytes)
    }

    /// The two directions, for a side that sends and receives in different tasks.
    /// There is never a second copy of a key.
    #[must_use]
    pub fn split(self) -> (Sealer, Opener) {
        (self.sealer, self.opener)
    }
}

/// The sending half of a session.
pub struct Sealer(Direction);

impl Sealer {
    /// Seal one frame: the payload is encrypted and the header is authenticated.
    /// It is encrypted straight into the message, without a copy on the way.
    pub fn seal(&mut self, frame: &Frame) -> Result<Vec<u8>, CryptoError> {
        let len = frame.payload.len();
        if len > crate::MAX_PAYLOAD - TAG_LEN {
            return Err(FrameError::PayloadTooLarge(len).into());
        }
        let mut out = frame.start(len + TAG_LEN)?;
        let nonce = nonce_bytes(self.0.counter);
        let (header, body) = out.split_at_mut(HEADER_LEN);
        let (text, rest) = body.split_at_mut(len);
        let buffer = InOutBuf::new(&frame.payload, text).map_err(|_| CryptoError::Rejected)?;
        let tag = self
            .0
            .cipher
            .encrypt_inout_detached(&nonce.into(), header, buffer)
            .map_err(|_| CryptoError::Rejected)?;
        rest[..TAG_LEN].copy_from_slice(&tag);
        self.0.advance()?;
        Ok(out)
    }
}

/// The receiving half of a session.
pub struct Opener(Direction);

impl Opener {
    /// Open one sealed frame from its wire bytes.
    pub fn open(&mut self, bytes: &[u8]) -> Result<Frame, CryptoError> {
        let wire = Wire::parse(bytes)?;
        let (text, tag) = wire
            .payload
            .split_last_chunk::<TAG_LEN>()
            .ok_or(CryptoError::Rejected)?;
        let nonce = nonce_bytes(self.0.counter);
        let mut payload = vec![0; text.len()];
        let buffer = InOutBuf::new(text, &mut payload).map_err(|_| CryptoError::Rejected)?;
        self.0
            .cipher
            .decrypt_inout_detached(&nonce.into(), &bytes[..HEADER_LEN], buffer, tag.into())
            .map_err(|_| CryptoError::Rejected)?;
        self.0.advance()?;
        Ok(wire.with_payload(payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::FrameKind;

    const NONCE: [u8; 32] = [7u8; 32];

    /// The client and the relay have to turn their keys after the same frame, and an
    /// old key must be of no use afterwards.
    #[test]
    fn one_time_keys_are_turned_forward() {
        let mut client = SessionCipher::one_time_client("tok", &[1; 64], b"said");
        let mut relay = SessionCipher::one_time_server("tok", &[1; 64], b"said");
        let first = client.sealer.0.key.clone().expect("kept to be turned");
        for number in 0..=2 * TURN_EVERY {
            let frame = Frame::new(FrameKind::Data, 1, number.to_be_bytes().to_vec());
            let sealed = client.seal(&frame).unwrap();
            assert_eq!(relay.open(&sealed).unwrap().payload, frame.payload);
        }
        assert_ne!(client.sealer.0.key, Some(first.clone()));
        let mut stale = Direction::new(*first, true);
        stale.counter = client.sealer.0.counter;
        let sealed = client
            .seal(&Frame::new(FrameKind::Data, 1, vec![5; 20]))
            .unwrap();
        relay.opener.0 = stale;
        assert!(relay.open(&sealed).is_err());
    }

    #[test]
    fn client_and_server_round_trip_data_and_empty_frames() {
        let mut client = SessionCipher::client("token-1", &NONCE);
        let mut server = SessionCipher::server("token-1", &NONCE);
        let frame = Frame {
            kind: FrameKind::Data,
            stream_id: 42,
            payload: b"merhaba dunya".to_vec(),
            padding: vec![9u8; 12],
        };
        let sealed = client.seal(&frame).expect("seal");
        let opened = server.open(&sealed).expect("open");
        assert_eq!(opened.kind, frame.kind);
        assert_eq!(opened.stream_id, frame.stream_id);
        assert_eq!(opened.payload, frame.payload);
        assert_eq!(opened.padding.len(), frame.padding.len());

        let pad = Frame::new(FrameKind::Pad, 0, Vec::new());
        let sealed = client.seal(&pad).expect("seal pad");
        assert_eq!(sealed.len(), HEADER_LEN + TAG_LEN);
        assert_eq!(server.open(&sealed).expect("open pad").kind, FrameKind::Pad);

        // Server reply goes the other direction with its own counter.
        let reply = Frame::new(FrameKind::DnsResponse, 3, b"answer".to_vec());
        let sealed = server.seal(&reply).expect("seal reply");
        assert_eq!(client.open(&sealed).expect("open reply"), reply);
    }

    #[test]
    fn ciphertext_does_not_contain_the_plaintext() {
        let mut client = SessionCipher::client("token", &NONCE);
        let frame = Frame::new(FrameKind::Open, 1, b"secret-host.example".to_vec());
        let sealed = client.seal(&frame).expect("seal");
        assert!(
            !sealed
                .windows(b"secret-host".len())
                .any(|w| w == b"secret-host")
        );
    }

    #[test]
    fn tampering_and_wrong_token_are_rejected() {
        let mut client = SessionCipher::client("token-1", &NONCE);
        let mut other = SessionCipher::server("token-2", &NONCE);
        let frame = Frame::new(FrameKind::Data, 1, b"data".to_vec());
        let sealed = client.seal(&frame).expect("seal");
        assert_eq!(other.open(&sealed), Err(CryptoError::Rejected));

        let mut flipped = sealed.clone();
        let last = flipped.len() - 20;
        flipped[last] ^= 0x01;
        let mut server = SessionCipher::server("token-1", &NONCE);
        assert_eq!(server.open(&flipped), Err(CryptoError::Rejected));
    }

    #[test]
    fn replay_with_wrong_counter_is_rejected() {
        let mut client = SessionCipher::client("token", &NONCE);
        let mut server = SessionCipher::server("token", &NONCE);
        let first = client
            .seal(&Frame::new(FrameKind::Data, 1, b"one".to_vec()))
            .expect("seal");
        let second = client
            .seal(&Frame::new(FrameKind::Data, 1, b"two".to_vec()))
            .expect("seal");
        assert!(server.open(&first).is_ok());
        // Skipping the second frame and replaying the first breaks the counter.
        assert_eq!(server.open(&first), Err(CryptoError::Rejected));
        assert!(server.open(&second).is_ok());
    }

    /// The wire form must not change: client and relay are updated separately. The
    /// expected bytes come from the version before the payload was sealed in place.
    #[test]
    fn sealed_bytes_stay_the_same() {
        let mut client = SessionCipher::client("token", &NONCE);
        let mut all = Vec::new();
        for len in [0, 1, 63, 64, 65, 1000, 32_768] {
            let payload = (0..len).map(|i| (i % 251) as u8).collect();
            all.extend(
                client
                    .seal(&Frame::new(FrameKind::Data, 9, payload))
                    .unwrap(),
            );
        }
        let digest = <Sha256 as sha2::Digest>::digest(&all);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "5d7fdcd481f2d94847a4c3e28fb479ab95a3bcaeee6578dab3c65dee4b822cd1"
        );
    }

    #[test]
    fn a_payload_shorter_than_the_tag_is_rejected() {
        let mut server = SessionCipher::server("token", &NONCE);
        let bytes = Frame::new(FrameKind::Data, 1, vec![0; TAG_LEN - 1]).encode();
        assert_eq!(server.open(&bytes.unwrap()), Err(CryptoError::Rejected));
    }

    #[test]
    fn header_fields_are_authenticated() {
        let mut client = SessionCipher::client("token", &NONCE);
        let mut server = SessionCipher::server("token", &NONCE);
        let frame = Frame::new(FrameKind::Data, 1, b"data".to_vec());
        let mut sealed = client.seal(&frame).expect("seal");
        sealed[7] ^= 0x01; // stream_id tampered
        assert_eq!(server.open(&sealed), Err(CryptoError::Rejected));
    }
}
