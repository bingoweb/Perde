//! Integration tests for the relay: health, handshake, streams and DNS.

use futures_util::{SinkExt, StreamExt};
use perde_core::frame::{Frame, FrameKind, open_payload};
use perde_relay::{AppState, RelayConfig, auth, router};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

async fn start_relay(
    token: &str,
    allowed_ports: Vec<u16>,
    allow_private: bool,
    dns: SocketAddr,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = RelayConfig {
        token: token.to_owned(),
        allowed_ports,
        dns_upstream: dns,
        dns_fallback: None,
        allow_private_targets: allow_private,
        dns_timeout: Duration::from_millis(300),
    };
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(AppState::new(config))).await;
    });
    addr
}

async fn connect(addr: SocketAddr) -> WebSocketStream<TcpStream> {
    let tcp = TcpStream::connect(addr).await.unwrap();
    let url = format!("ws://{addr}/tunnel");
    let (ws, _) = tokio_tungstenite::client_async(url, tcp).await.unwrap();
    ws
}

async fn send(ws: &mut WebSocketStream<TcpStream>, frame: &Frame) {
    let bytes = frame.encode().unwrap();
    ws.send(Message::Binary(bytes.into())).await.unwrap();
}

async fn recv(ws: &mut WebSocketStream<TcpStream>) -> Frame {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("frame timeout")
            .expect("stream ended")
            .expect("websocket error");
        if let Message::Binary(bytes) = msg {
            return Frame::decode(&bytes).expect("relay frame");
        }
    }
}

/// Authenticated session: every frame after AuthOk is sealed with the
/// end-to-end key derived from the token and the handshake nonce.
struct Client {
    ws: WebSocketStream<TcpStream>,
    cipher: perde_core::crypto::SessionCipher,
}

impl Client {
    async fn send(&mut self, frame: &Frame) {
        let bytes = self.cipher.seal(frame).unwrap();
        self.ws.send(Message::Binary(bytes.into())).await.unwrap();
    }

    async fn recv(&mut self) -> Frame {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), self.ws.next())
                .await
                .expect("frame timeout")
                .expect("stream ended")
                .expect("websocket error");
            if let Message::Binary(bytes) = msg {
                return self.cipher.open(&bytes).expect("relay frame");
            }
        }
    }
}

async fn authenticated(addr: SocketAddr, token: &str) -> Client {
    let mut ws = connect(addr).await;
    let challenge = recv(&mut ws).await;
    assert_eq!(challenge.kind, FrameKind::Challenge);
    assert_eq!(challenge.stream_id, 0);
    assert_eq!(challenge.payload.len(), auth::NONCE_LEN + 1);
    let proof = auth::proof(token, &challenge.payload);
    send(&mut ws, &Frame::new(FrameKind::Auth, 0, proof)).await;
    let ok = recv(&mut ws).await;
    assert_eq!(ok.kind, FrameKind::AuthOk);
    Client {
        ws,
        cipher: perde_core::crypto::SessionCipher::client(token, &challenge.payload),
    }
}

async fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if stream.write_all(&buf[..read]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    port
}

/// The target speaks first, so its data and the relay's OpenOk race each other.
#[tokio::test]
async fn open_ok_always_comes_before_the_first_data() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.write_all(b"greeting").await;
        }
    });
    let addr = start_relay("tok", vec![port], true, "127.0.0.1:1".parse().unwrap()).await;
    let mut client = authenticated(addr, "tok").await;
    for id in 1..=200 {
        let open = Frame::new(FrameKind::Open, id, open_payload("127.0.0.1", port));
        client.send(&open).await;
    }
    let mut open = std::collections::HashSet::new();
    let mut greeted = 0;
    while greeted < 200 {
        let frame = client.recv().await;
        match frame.kind {
            FrameKind::OpenOk => assert!(open.insert(frame.stream_id)),
            FrameKind::Data => {
                assert!(open.contains(&frame.stream_id));
                greeted += 1;
            }
            FrameKind::Close => {}
            other => panic!("{other:?}"),
        }
    }
}

/// A client that has not reported anything is an older one: no Report for it.
#[tokio::test]
async fn only_a_reporting_client_gets_reports() {
    let port = echo_server().await;
    let addr = start_relay("tok", vec![port], true, "127.0.0.1:1".parse().unwrap()).await;
    for reporting in [false, true] {
        let mut client = authenticated(addr, "tok").await;
        if reporting {
            client
                .send(&Frame::new(FrameKind::Report, 0, vec![0; 8]))
                .await;
        }
        let open = Frame::new(FrameKind::Open, 1, open_payload("127.0.0.1", port));
        client.send(&open).await;
        for _ in 0..3 {
            client
                .send(&Frame::new(FrameKind::Data, 1, vec![7; 32 * 1024]))
                .await;
        }
        let (mut echoed, mut reports) = (0, 0);
        while echoed < 3 * 32 * 1024 {
            let frame = client.recv().await;
            match frame.kind {
                FrameKind::Data => echoed += frame.payload.len(),
                FrameKind::Report => reports += 1,
                _ => {}
            }
        }
        assert_eq!(reports > 0, reporting);
    }
}

#[tokio::test]
async fn healthz_returns_version_and_protocol() {
    let addr = start_relay("tok", vec![443], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("\"ok\":true"), "{response}");
    assert!(
        response.contains(&format!("\"version\":\"{}\"", env!("CARGO_PKG_VERSION"))),
        "{response}"
    );
    assert!(response.contains("\"protocol\":2"), "{response}");
}

#[tokio::test]
async fn unknown_path_is_not_found() {
    let addr = start_relay("tok", vec![443], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /nope HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
}

#[tokio::test]
async fn wrong_token_gets_auth_fail_and_close() {
    let addr = start_relay(
        "right-token",
        vec![443],
        false,
        "127.0.0.1:1".parse().unwrap(),
    )
    .await;
    let mut ws = connect(addr).await;
    let challenge = recv(&mut ws).await;
    assert_eq!(challenge.kind, FrameKind::Challenge);
    let wrong = auth::proof("wrong-token", &challenge.payload);
    send(&mut ws, &Frame::new(FrameKind::Auth, 0, wrong)).await;
    let reply = recv(&mut ws).await;
    assert_eq!(reply.kind, FrameKind::AuthFail);
    let next = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("close timeout");
    assert!(matches!(next, None | Some(Ok(Message::Close(_)))));
}

#[tokio::test]
async fn raw_token_is_not_accepted_as_proof() {
    let addr = start_relay(
        "right-token",
        vec![443],
        false,
        "127.0.0.1:1".parse().unwrap(),
    )
    .await;
    let mut ws = connect(addr).await;
    let _challenge = recv(&mut ws).await;
    send(
        &mut ws,
        &Frame::new(FrameKind::Auth, 0, b"right-token".to_vec()),
    )
    .await;
    assert_eq!(recv(&mut ws).await.kind, FrameKind::AuthFail);
}

#[tokio::test]
async fn malformed_frame_closes_the_connection() {
    let addr = start_relay("tok", vec![443], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut ws = connect(addr).await;
    let challenge = recv(&mut ws).await;
    let proof = auth::proof("tok", &challenge.payload);
    send(&mut ws, &Frame::new(FrameKind::Auth, 0, proof)).await;
    assert_eq!(recv(&mut ws).await.kind, FrameKind::AuthOk);
    ws.send(Message::Binary(vec![0xFF; 4].into()))
        .await
        .unwrap();
    let next = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("close timeout");
    assert!(matches!(next, None | Some(Ok(Message::Close(_)) | Err(_))));
}

#[tokio::test]
async fn streams_relay_data_concurrently_and_close() {
    let echo_port = echo_server().await;
    let addr = start_relay("tok", vec![echo_port], true, "127.0.0.1:1".parse().unwrap()).await;
    let mut client = authenticated(addr, "tok").await;

    client
        .send(&Frame::new(
            FrameKind::Open,
            1,
            open_payload("127.0.0.1", echo_port),
        ))
        .await;
    client
        .send(&Frame::new(
            FrameKind::Open,
            2,
            open_payload("127.0.0.1", echo_port),
        ))
        .await;
    let mut opened = [client.recv().await, client.recv().await];
    opened.sort_by_key(|f| f.stream_id);
    assert_eq!(opened[0].kind, FrameKind::OpenOk);
    assert_eq!(opened[1].kind, FrameKind::OpenOk);
    assert_eq!(opened[0].stream_id, 1);
    assert_eq!(opened[1].stream_id, 2);

    client
        .send(&Frame::new(FrameKind::Data, 1, b"bir".to_vec()))
        .await;
    client
        .send(&Frame::new(FrameKind::Data, 2, b"iki".to_vec()))
        .await;
    let mut received = [client.recv().await, client.recv().await];
    received.sort_by_key(|f| f.stream_id);
    assert_eq!(received[0].kind, FrameKind::Data);
    assert_eq!(received[0].payload, b"bir");
    assert_eq!(received[1].payload, b"iki");

    client
        .send(&Frame::new(FrameKind::Close, 1, Vec::new()))
        .await;
    let mut closed = Vec::new();
    while closed.is_empty() {
        let frame = client.recv().await;
        if frame.kind == FrameKind::Close {
            closed.push(frame.stream_id);
        }
    }
    assert_eq!(closed, vec![1]);
    client
        .send(&Frame::new(FrameKind::Close, 2, Vec::new()))
        .await;
}

#[tokio::test]
async fn disallowed_port_is_refused() {
    let addr = start_relay("tok", vec![80, 443], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut client = authenticated(addr, "tok").await;
    client
        .send(&Frame::new(
            FrameKind::Open,
            1,
            open_payload("example.com", 22),
        ))
        .await;
    let reply = client.recv().await;
    assert_eq!(reply.stream_id, 1);
    assert_eq!(reply.kind, FrameKind::OpenError);
    assert_eq!(reply.payload, b"port not allowed");
}

#[tokio::test]
async fn private_and_loopback_targets_are_refused() {
    let addr = start_relay("tok", vec![80, 443], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut client = authenticated(addr, "tok").await;
    for (id, host) in [
        (1u32, "127.0.0.1"),
        (2, "10.0.0.5"),
        (3, "192.168.1.1"),
        (4, "169.254.169.254"),
        (5, "::1"),
    ] {
        client
            .send(&Frame::new(FrameKind::Open, id, open_payload(host, 80)))
            .await;
        let reply = client.recv().await;
        assert_eq!(reply.stream_id, id);
        assert_eq!(reply.kind, FrameKind::OpenError, "host {host}");
        assert_eq!(reply.payload, b"address not allowed", "host {host}");
    }
}

#[tokio::test]
async fn bad_open_payload_and_stream_zero_are_refused() {
    let addr = start_relay("tok", vec![80], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut client = authenticated(addr, "tok").await;
    client
        .send(&Frame::new(FrameKind::Open, 1, vec![0x00]))
        .await;
    let reply = client.recv().await;
    assert_eq!(reply.kind, FrameKind::OpenError);
    assert_eq!(reply.payload, b"bad open payload");
    client
        .send(&Frame::new(
            FrameKind::Open,
            0,
            open_payload("example.com", 80),
        ))
        .await;
    let reply = client.recv().await;
    assert_eq!(reply.kind, FrameKind::OpenError);
    assert_eq!(reply.payload, b"stream id 0");
}

#[tokio::test]
async fn dns_query_reaches_upstream_and_answer_returns() {
    let stub = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let upstream = stub.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while let Ok((read, peer)) = stub.recv_from(&mut buf).await {
            let mut reply = b"answer:".to_vec();
            reply.extend_from_slice(&buf[..read]);
            let _ = stub.send_to(&reply, peer).await;
        }
    });
    let addr = start_relay("tok", vec![80], false, upstream).await;
    let mut client = authenticated(addr, "tok").await;
    client
        .send(&Frame::new(FrameKind::DnsQuery, 9, b"query".to_vec()))
        .await;
    let reply = client.recv().await;
    assert_eq!(reply.kind, FrameKind::DnsResponse);
    assert_eq!(reply.stream_id, 9);
    assert_eq!(reply.payload, b"answer:query");
}

#[tokio::test]
async fn dns_failure_returns_empty_payload() {
    let dead = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let upstream = dead.local_addr().unwrap();
    drop(dead);
    let addr = start_relay("tok", vec![80], false, upstream).await;
    let mut client = authenticated(addr, "tok").await;
    client
        .send(&Frame::new(FrameKind::DnsQuery, 3, b"query".to_vec()))
        .await;
    let reply = client.recv().await;
    assert_eq!(reply.kind, FrameKind::DnsResponse);
    assert_eq!(reply.payload.len(), 0);
}

#[tokio::test]
async fn tcp_dns_reuses_configured_resolver_for_sequential_queries() {
    let port = echo_server().await;
    let addr = start_relay(
        "tok",
        vec![53],
        false,
        SocketAddr::from(([127, 0, 0, 1], port)),
    )
    .await;
    let mut client = authenticated(addr, "tok").await;
    client
        .send(&Frame::new(
            FrameKind::Open,
            5,
            open_payload("192.168.1.1", 53),
        ))
        .await;
    assert_eq!(client.recv().await.kind, FrameKind::OpenOk);
    for id in [1, 2] {
        let query = vec![0, 2, 0, id];
        client
            .send(&Frame::new(FrameKind::Data, 5, query.clone()))
            .await;
        let mut result = Vec::new();
        while result.len() < query.len() {
            let reply = client.recv().await;
            assert_eq!(reply.kind, FrameKind::Data);
            result.extend(reply.payload);
        }
        assert_eq!(result, query);
    }
}

/// A client that adds its own random bytes: they enter the proof and the keys.
#[tokio::test]
async fn keys_include_the_client_nonce() {
    let port = echo_server().await;
    let relay = start_relay("tok", vec![port], true, "127.0.0.1:1".parse().unwrap()).await;
    let mut ws = connect(relay).await;
    let challenge = recv(&mut ws).await;
    assert_eq!(challenge.payload.len(), auth::NONCE_LEN + 1);
    assert_eq!(
        challenge.payload[auth::NONCE_LEN],
        perde_core::HANDSHAKE_VERSION
    );
    let own = [9u8; auth::NONCE_LEN];
    let salt = [challenge.payload.as_slice(), &own].concat();
    let payload = [auth::proof("tok", &salt).as_slice(), &own].concat();
    send(&mut ws, &Frame::new(FrameKind::Auth, 0, payload)).await;
    assert_eq!(recv(&mut ws).await.kind, FrameKind::AuthOk);
    let cipher = perde_core::crypto::SessionCipher::client("tok", &salt);
    let mut client = Client { ws, cipher };
    let open = Frame::new(FrameKind::Open, 1, open_payload("127.0.0.1", port));
    client.send(&open).await;
    assert_eq!(client.recv().await.kind, FrameKind::OpenOk);
}

/// A client that offers one-time keys gets them, and the relay keeps up with a session
/// long enough for the keys to be turned.
#[tokio::test]
async fn one_time_keys_carry_a_long_session() {
    use perde_core::exchange::{ANSWER_LEN, Offer};
    let port = echo_server().await;
    let relay = start_relay("tok", vec![port], true, "127.0.0.1:1".parse().unwrap()).await;
    let mut ws = connect(relay).await;
    let challenge = recv(&mut ws).await;
    let offer = Offer::new("tok", &challenge.payload).expect("offer");
    send(
        &mut ws,
        &Frame::new(FrameKind::Auth, 0, offer.auth().to_vec()),
    )
    .await;
    let ok = recv(&mut ws).await;
    assert_eq!(ok.kind, FrameKind::AuthOk);
    assert_eq!(ok.payload.len(), 1 + ANSWER_LEN);
    assert_eq!(ok.payload[0], perde_core::FEATURES);
    let cipher = offer.finish("tok", &ok.payload[1..]).expect("the relay");
    let mut client = Client { ws, cipher };
    let open = Frame::new(FrameKind::Open, 1, open_payload("127.0.0.1", port));
    client.send(&open).await;
    let opened = client.recv().await;
    assert_eq!(opened.kind, FrameKind::OpenOk);
    let origin = perde_core::origin::Origin::from_bytes(&opened.payload).expect("origin");
    assert!(origin.answered < Duration::from_secs(1) && origin.place.is_none());
    for number in 0..5_000u32 {
        let text = number.to_be_bytes().to_vec();
        client
            .send(&Frame::new(FrameKind::Data, 1, text.clone()))
            .await;
        let mut back = Vec::new();
        while back.len() < text.len() {
            let frame = client.recv().await;
            if frame.kind == FrameKind::Data {
                back.extend(frame.payload);
            }
        }
        assert_eq!(back, text);
    }
}

#[tokio::test]
async fn one_time_keys_with_a_wrong_token_are_refused() {
    let relay = start_relay("tok", vec![80], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut ws = connect(relay).await;
    let challenge = recv(&mut ws).await;
    let offer = perde_core::exchange::Offer::new("other", &challenge.payload).expect("offer");
    send(
        &mut ws,
        &Frame::new(FrameKind::Auth, 0, offer.auth().to_vec()),
    )
    .await;
    assert_eq!(recv(&mut ws).await.kind, FrameKind::AuthFail);
}

#[tokio::test]
async fn a_client_nonce_the_proof_does_not_cover_is_refused() {
    let relay = start_relay("tok", vec![80], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut ws = connect(relay).await;
    let challenge = recv(&mut ws).await;
    let own = [9u8; auth::NONCE_LEN];
    let payload = [auth::proof("tok", &challenge.payload).as_slice(), &own].concat();
    send(&mut ws, &Frame::new(FrameKind::Auth, 0, payload)).await;
    assert_eq!(recv(&mut ws).await.kind, FrameKind::AuthFail);
}

/// Nobody may make the relay hold more than one frame's worth of bytes: the
/// announced length alone ends the connection, long before the data arrives.
#[tokio::test]
async fn an_oversized_message_is_refused_at_once() {
    let relay = start_relay("tok", vec![80], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut ws = connect(relay).await;
    recv(&mut ws).await;
    // A masked binary message that announces 32 MiB and then sends almost nothing.
    let mut start = vec![0x82, 0x80 | 127];
    start.extend_from_slice(&(32u64 << 20).to_be_bytes());
    start.extend_from_slice(&[0; 4]);
    start.extend_from_slice(&[0; 64]);
    ws.get_mut().write_all(&start).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(message)) = ws.next().await {
            if message.is_close() {
                break;
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the relay still waits for the rest");
}

/// Run by the release pipeline against the service installed from deploy/: the
/// restrictions of the unit must still allow name lookups and connections.
#[tokio::test]
#[ignore = "needs the installed relay service"]
async fn installed_service_carries_a_page_and_a_name() {
    let token = std::env::var("PERDE_SMOKE_TOKEN").expect("PERDE_SMOKE_TOKEN");
    let relay: SocketAddr = "127.0.0.1:18100".parse().unwrap();
    for _ in 0..50 {
        if TcpStream::connect(relay).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut client = authenticated(relay, token.trim()).await;
    let open = Frame::new(FrameKind::Open, 1, open_payload("example.com", 80));
    client.send(&open).await;
    assert_eq!(client.recv().await.kind, FrameKind::OpenOk);
    let request = b"GET / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n";
    client
        .send(&Frame::new(FrameKind::Data, 1, request.to_vec()))
        .await;
    let page = client.recv().await;
    assert_eq!(page.kind, FrameKind::Data);
    assert!(page.payload.starts_with(b"HTTP/1.1 "));
    // One A question for example.com.
    let query =
        b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01";
    client
        .send(&Frame::new(FrameKind::DnsQuery, 2, query.to_vec()))
        .await;
    loop {
        let answer = client.recv().await;
        if answer.kind == FrameKind::DnsResponse {
            assert!(answer.payload.len() > query.len(), "no answer");
            break;
        }
    }
}

#[tokio::test]
async fn the_usage_is_told_like_a_target_would() {
    let relay = start_relay("tok", vec![80], false, "127.0.0.1:1".parse().unwrap()).await;
    let mut client = authenticated(relay, "tok").await;
    let open = Frame::new(FrameKind::Open, 5, open_payload(perde_core::USAGE_HOST, 1));
    client.send(&open).await;
    // This relay counts nothing: its main program does not run here.
    let answer = client.recv().await;
    assert_eq!((answer.kind, answer.stream_id), (FrameKind::OpenError, 5));
    assert_eq!(answer.payload, b"not counted yet");
}
