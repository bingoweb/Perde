//! Tunnel frame format shared by client and relay.

use crate::{MAX_PADDING, MAX_PAYLOAD};
use std::fmt;

/// Frame kinds carried inside the tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    Challenge,
    Auth,
    AuthOk,
    AuthFail,
    Open,
    OpenOk,
    OpenError,
    Data,
    Close,
    DnsQuery,
    DnsResponse,
    Pad,
    /// Data bytes that have arrived so far (`flow`).
    Report,
}

impl FrameKind {
    #[must_use]
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Challenge => 0x01,
            Self::Auth => 0x02,
            Self::AuthOk => 0x03,
            Self::AuthFail => 0x04,
            Self::Open => 0x05,
            Self::OpenOk => 0x06,
            Self::OpenError => 0x07,
            Self::Data => 0x08,
            Self::Close => 0x09,
            Self::DnsQuery => 0x0A,
            Self::DnsResponse => 0x0B,
            Self::Pad => 0x0C,
            Self::Report => 0x0D,
        }
    }

    #[must_use]
    pub fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0x01 => Self::Challenge,
            0x02 => Self::Auth,
            0x03 => Self::AuthOk,
            0x04 => Self::AuthFail,
            0x05 => Self::Open,
            0x06 => Self::OpenOk,
            0x07 => Self::OpenError,
            0x08 => Self::Data,
            0x09 => Self::Close,
            0x0A => Self::DnsQuery,
            0x0B => Self::DnsResponse,
            0x0C => Self::Pad,
            0x0D => Self::Report,
            _ => return None,
        })
    }
}

/// Size of the fixed header in bytes.
pub const HEADER_LEN: usize = 12;

/// Error returned when a frame cannot be encoded or decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    TruncatedHeader,
    UnexpectedEnd,
    TrailingBytes(usize),
    UnknownKind(u8),
    NonZeroFlags(u8),
    PayloadTooLarge(usize),
    PaddingTooLarge(usize),
    BadOpenPayload,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TruncatedHeader => write!(f, "frame header is shorter than {HEADER_LEN} bytes"),
            Self::UnexpectedEnd => write!(f, "frame body is shorter than its header claims"),
            Self::TrailingBytes(n) => write!(f, "frame has {n} trailing bytes"),
            Self::UnknownKind(kind) => write!(f, "unknown frame kind 0x{kind:02X}"),
            Self::NonZeroFlags(flags) => write!(f, "unsupported frame flags 0x{flags:02X}"),
            Self::PayloadTooLarge(len) => {
                write!(f, "frame payload of {len} bytes exceeds the limit")
            }
            Self::PaddingTooLarge(len) => {
                write!(f, "frame padding of {len} bytes exceeds the limit")
            }
            Self::BadOpenPayload => write!(f, "Open frame payload is malformed"),
        }
    }
}

impl std::error::Error for FrameError {}

/// A tunnel frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub stream_id: u32,
    pub payload: Vec<u8>,
    pub padding: Vec<u8>,
}

impl Frame {
    #[must_use]
    pub fn new(kind: FrameKind, stream_id: u32, payload: Vec<u8>) -> Self {
        Self {
            kind,
            stream_id,
            payload,
            padding: Vec::new(),
        }
    }

    /// Encode the frame into its wire representation.
    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        if self.payload.len() > MAX_PAYLOAD {
            return Err(FrameError::PayloadTooLarge(self.payload.len()));
        }
        if self.padding.len() > MAX_PADDING {
            return Err(FrameError::PaddingTooLarge(self.padding.len()));
        }
        if self.padding.len() > usize::from(u16::MAX) {
            return Err(FrameError::PaddingTooLarge(self.padding.len()));
        }
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len() + self.padding.len());
        let padding_len = self.padding.len();
        out.push(self.kind.to_u8());
        out.push(0);
        out.extend_from_slice(&(self.padding.len() as u16).to_be_bytes());
        out.extend_from_slice(&self.stream_id.to_be_bytes());
        out.extend_from_slice(&(self.payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.payload);
        if padding_len > 0 {
            let start = out.len();
            out.resize(start + padding_len, 0);
            use rand::RngExt;
            rand::rng().fill(&mut out[start..]);
        }
        Ok(out)
    }

    /// Decode one frame from its wire representation.
    pub fn decode(input: &[u8]) -> Result<Self, FrameError> {
        if input.len() < HEADER_LEN {
            return Err(FrameError::TruncatedHeader);
        }
        let kind = FrameKind::from_u8(input[0]).ok_or(FrameError::UnknownKind(input[0]))?;
        if input[1] != 0 {
            return Err(FrameError::NonZeroFlags(input[1]));
        }
        let padding_len = usize::from(u16::from_be_bytes([input[2], input[3]]));
        let stream_id = u32::from_be_bytes([input[4], input[5], input[6], input[7]]);
        let payload_len = u32::from_be_bytes([input[8], input[9], input[10], input[11]]) as usize;
        if payload_len > MAX_PAYLOAD {
            return Err(FrameError::PayloadTooLarge(payload_len));
        }
        if padding_len > MAX_PADDING {
            return Err(FrameError::PaddingTooLarge(padding_len));
        }
        let body_len = payload_len
            .checked_add(padding_len)
            .ok_or(FrameError::PayloadTooLarge(payload_len))?;
        let end = HEADER_LEN + body_len;
        if input.len() < end {
            return Err(FrameError::UnexpectedEnd);
        }
        if input.len() > end {
            return Err(FrameError::TrailingBytes(input.len() - end));
        }
        Ok(Self {
            kind,
            stream_id,
            payload: input[HEADER_LEN..HEADER_LEN + payload_len].to_vec(),
            padding: input[HEADER_LEN + payload_len..end].to_vec(),
        })
    }
}

/// Build the payload of an Open frame: port big-endian, then the host as UTF-8 with no NUL.
#[must_use]
pub fn open_payload(host: &str, port: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + host.len());
    out.extend_from_slice(&port.to_be_bytes());
    out.extend_from_slice(host.as_bytes());
    out
}

/// Parse the payload of an Open frame.
pub fn parse_open_payload(payload: &[u8]) -> Result<(String, u16), FrameError> {
    if payload.len() < 2 || payload.len() > 2 + 253 {
        return Err(FrameError::BadOpenPayload);
    }
    let port = u16::from_be_bytes([payload[0], payload[1]]);
    let host_bytes = &payload[2..];
    if host_bytes.is_empty() || host_bytes.contains(&0) {
        return Err(FrameError::BadOpenPayload);
    }
    let host = std::str::from_utf8(host_bytes).map_err(|_| FrameError::BadOpenPayload)?;
    if host.chars().any(char::is_whitespace) {
        return Err(FrameError::BadOpenPayload);
    }
    Ok((host.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KINDS: [FrameKind; 13] = [
        FrameKind::Challenge,
        FrameKind::Auth,
        FrameKind::AuthOk,
        FrameKind::AuthFail,
        FrameKind::Open,
        FrameKind::OpenOk,
        FrameKind::OpenError,
        FrameKind::Data,
        FrameKind::Close,
        FrameKind::DnsQuery,
        FrameKind::DnsResponse,
        FrameKind::Pad,
        FrameKind::Report,
    ];

    #[test]
    fn kind_round_trips_through_u8() {
        for kind in ALL_KINDS {
            let value = kind.to_u8();
            assert_eq!(FrameKind::from_u8(value), Some(kind));
        }
        assert_eq!(FrameKind::from_u8(0x00), None);
        assert_eq!(FrameKind::from_u8(0x0E), None);
        assert_eq!(FrameKind::from_u8(0xFF), None);
        assert_eq!(FrameKind::Challenge.to_u8(), 0x01);
        assert_eq!(FrameKind::DnsResponse.to_u8(), 0x0B);
        assert_eq!(FrameKind::Pad.to_u8(), 0x0C);
    }

    #[test]
    fn round_trip_all_kinds_without_padding() {
        for (index, kind) in ALL_KINDS.into_iter().enumerate() {
            let frame = Frame::new(kind, index as u32 + 1, vec![index as u8; index]);
            let bytes = frame.encode().expect("encode");
            assert_eq!(bytes.len(), HEADER_LEN + index);
            assert_eq!(Frame::decode(&bytes).expect("decode"), frame);
        }
    }

    #[test]
    fn round_trip_with_padding() {
        let mut frame = Frame::new(FrameKind::Data, 7, b"hello".to_vec());
        frame.padding = vec![0; 33];
        let bytes = frame.encode().expect("encode");
        assert_eq!(bytes.len(), HEADER_LEN + 5 + 33);
        let decoded = Frame::decode(&bytes).expect("decode");
        assert_eq!(decoded.payload, b"hello");
        assert_eq!(decoded.padding.len(), 33);
    }

    #[test]
    fn padding_bytes_are_randomised_on_every_encode() {
        let mut frame = Frame::new(FrameKind::Data, 7, b"hello".to_vec());
        frame.padding = vec![0; 64];
        let first = frame.encode().expect("encode");
        let second = frame.encode().expect("encode");
        let first_padding = &first[HEADER_LEN + 5..];
        let second_padding = &second[HEADER_LEN + 5..];
        assert_ne!(first_padding, second_padding);
        assert!(first_padding.iter().any(|byte| *byte != 0));
        assert_eq!(&first[..HEADER_LEN + 5], &second[..HEADER_LEN + 5]);
    }

    #[test]
    fn pad_frames_round_trip() {
        let mut frame = Frame::new(FrameKind::Pad, 0, Vec::new());
        frame.padding = vec![0; 40];
        let bytes = frame.encode().expect("encode");
        let decoded = Frame::decode(&bytes).expect("decode");
        assert_eq!(decoded.kind, FrameKind::Pad);
        assert_eq!(decoded.padding.len(), 40);
    }

    #[test]
    fn header_is_big_endian_twelve_bytes() {
        let frame = Frame::new(FrameKind::Open, 0x0102_0304, vec![9, 8]);
        let bytes = frame.encode().expect("encode");
        assert_eq!(
            &bytes[..12],
            &[
                0x05, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x00, 0x00, 0x00, 0x02
            ]
        );
    }

    #[test]
    fn rejects_truncated_header() {
        assert_eq!(Frame::decode(&[]), Err(FrameError::TruncatedHeader));
        assert_eq!(Frame::decode(&[0x08; 11]), Err(FrameError::TruncatedHeader));
    }

    #[test]
    fn rejects_unknown_kind() {
        let mut bytes = Frame::new(FrameKind::Data, 1, vec![])
            .encode()
            .expect("encode");
        bytes[0] = 0x7F;
        assert_eq!(Frame::decode(&bytes), Err(FrameError::UnknownKind(0x7F)));
    }

    #[test]
    fn rejects_non_zero_flags() {
        let mut bytes = Frame::new(FrameKind::Data, 1, vec![])
            .encode()
            .expect("encode");
        bytes[1] = 0x01;
        assert_eq!(Frame::decode(&bytes), Err(FrameError::NonZeroFlags(0x01)));
    }

    #[test]
    fn rejects_payload_over_limit_on_encode_and_decode() {
        let big = vec![0u8; MAX_PAYLOAD + 1];
        let frame = Frame::new(FrameKind::Data, 1, big);
        assert_eq!(
            frame.encode(),
            Err(FrameError::PayloadTooLarge(MAX_PAYLOAD + 1))
        );

        let mut bytes = vec![0u8; HEADER_LEN];
        bytes[0] = FrameKind::Data.to_u8();
        bytes[8..12].copy_from_slice(&((MAX_PAYLOAD as u32) + 1).to_be_bytes());
        assert_eq!(
            Frame::decode(&bytes),
            Err(FrameError::PayloadTooLarge(MAX_PAYLOAD + 1))
        );
    }

    #[test]
    fn accepts_payload_at_limit() {
        let frame = Frame::new(FrameKind::Data, 1, vec![1u8; MAX_PAYLOAD]);
        let bytes = frame.encode().expect("encode");
        assert_eq!(
            Frame::decode(&bytes).expect("decode").payload.len(),
            MAX_PAYLOAD
        );
    }

    #[test]
    fn rejects_padding_over_limit_on_encode_and_decode() {
        let mut frame = Frame::new(FrameKind::Data, 1, vec![]);
        frame.padding = vec![0u8; MAX_PADDING + 1];
        assert_eq!(
            frame.encode(),
            Err(FrameError::PaddingTooLarge(MAX_PADDING + 1))
        );

        let mut bytes = vec![0u8; HEADER_LEN];
        bytes[0] = FrameKind::Data.to_u8();
        bytes[2..4].copy_from_slice(&((MAX_PADDING as u16) + 1).to_be_bytes());
        assert_eq!(
            Frame::decode(&bytes),
            Err(FrameError::PaddingTooLarge(MAX_PADDING + 1))
        );
    }

    #[test]
    fn rejects_truncated_body() {
        let bytes = Frame::new(FrameKind::Data, 1, vec![1, 2, 3])
            .encode()
            .expect("encode");
        assert_eq!(
            Frame::decode(&bytes[..bytes.len() - 1]),
            Err(FrameError::UnexpectedEnd)
        );
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut bytes = Frame::new(FrameKind::Data, 1, vec![1])
            .encode()
            .expect("encode");
        bytes.push(0);
        assert_eq!(Frame::decode(&bytes), Err(FrameError::TrailingBytes(1)));
    }

    #[test]
    fn open_payload_round_trips() {
        let payload = open_payload("example.com", 443);
        assert_eq!(
            payload,
            [
                0x01, 0xBB, b'e', b'x', b'a', b'm', b'p', b'l', b'e', b'.', b'c', b'o', b'm'
            ]
        );
        assert_eq!(
            parse_open_payload(&payload),
            Ok(("example.com".to_owned(), 443))
        );
    }

    #[test]
    fn rejects_malformed_open_payload() {
        assert_eq!(parse_open_payload(&[]), Err(FrameError::BadOpenPayload));
        assert_eq!(parse_open_payload(&[0x00]), Err(FrameError::BadOpenPayload));
        assert_eq!(
            parse_open_payload(&[0x01, 0xBB]),
            Err(FrameError::BadOpenPayload)
        );
        assert_eq!(
            parse_open_payload(&[0x01, 0xBB, b'a', 0, b'b']),
            Err(FrameError::BadOpenPayload)
        );
        assert_eq!(
            parse_open_payload(&[0x01, 0xBB, 0xFF, 0xFE]),
            Err(FrameError::BadOpenPayload)
        );
        assert_eq!(
            parse_open_payload(&[0x01, 0xBB, b'a', b' ', b'b']),
            Err(FrameError::BadOpenPayload)
        );
        let too_long = vec![b'a'; 254];
        let mut payload = vec![0x01, 0xBB];
        payload.extend_from_slice(&too_long);
        assert_eq!(
            parse_open_payload(&payload),
            Err(FrameError::BadOpenPayload)
        );
    }
}
