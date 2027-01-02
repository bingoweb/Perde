//! End-to-end test: the real client tunnel against the real relay router over a
//! local WebSocket (no TLS), including UDP DNS and a TCP stream after it.

use perde_client::bridge::{self, DnsRequest, PortMap, Target};
use perde_client::health::TrafficHealth;
use perde_client::tunnel::Tunnel;
use perde_relay::{AppState, RelayConfig, router};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UdpSocket};
use tokio::sync::mpsc;

async fn start_relay(token: &str, dns: SocketAddr, extra_port: u16) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = RelayConfig {
        token: token.to_owned(),
        allowed_ports: vec![53, 80, 443, extra_port],
        dns_upstream: dns,
        dns_fallback: None,
        allow_private_targets: true,
        dns_timeout: Duration::from_millis(500),
    };
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(AppState::new(config))).await;
    });
    addr
}

/// A line in front of the relay: `delay` each way, `rate` bytes per second and the
/// deep buffers real lines have.
async fn slow_line(relay: SocketAddr, delay: Duration, rate: f64) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let relay = TcpStream::connect(relay).await.unwrap();
            let (client_read, client_write) = client.into_split();
            let (relay_read, relay_write) = relay.into_split();
            for (mut from, mut to) in [(client_read, relay_write), (relay_read, client_write)] {
                let (tx, mut rx) = mpsc::channel::<(tokio::time::Instant, Vec<u8>)>(512);
                tokio::spawn(async move {
                    let mut free = tokio::time::Instant::now();
                    let mut buf = vec![0; 16 * 1024];
                    while let Ok(read @ 1..) = from.read(&mut buf).await {
                        let took = Duration::from_secs_f64(read as f64 / rate);
                        free = free.max(tokio::time::Instant::now()) + took;
                        if tx.send((free + delay, buf[..read].to_vec())).await.is_err() {
                            break;
                        }
                    }
                });
                tokio::spawn(async move {
                    while let Some((at, bytes)) = rx.recv().await {
                        tokio::time::sleep_until(at).await;
                        if to.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    addr
}

/// The bridge as the capture layer uses it, with one application connection.
async fn application(
    tunnel: Arc<Tunnel>,
    target: u16,
    health: Arc<TrafficHealth>,
) -> (TcpStream, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bridge = listener.local_addr().unwrap();
    let ports = Arc::new(PortMap::for_port(bridge.port()));
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let target = Target {
        ip: [127, 0, 0, 1].into(),
        port: target,
    };
    ports.register(socket.local_addr().unwrap(), target);
    let bridge_task = tokio::spawn(async move {
        // The DNS side stays open for as long as the bridge runs.
        let (_dns, dns_rx) = mpsc::channel(1);
        let (inject, _replies) = mpsc::channel(1);
        bridge::run(
            vec![listener],
            tunnel,
            ports,
            dns_rx,
            inject,
            bridge::Shared {
                health,
                ..Default::default()
            },
        )
        .await;
    });
    (socket.connect(bridge).await.unwrap(), bridge_task)
}

/// The target answers only after the whole upload, so nothing but the upload itself
/// can wake the bridge once the first pieces are gone.
#[tokio::test]
async fn an_upload_that_starts_before_the_target_is_reached_goes_on() {
    const SIZE: usize = 2 * 1024 * 1024;
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = target.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut stream, _) = target.accept().await.unwrap();
        let mut body = Vec::new();
        stream.read_to_end(&mut body).await.unwrap();
        stream
            .write_all(&(body.len() as u64).to_be_bytes())
            .await
            .unwrap();
    });
    let relay = start_relay("tok", "127.0.0.1:1".parse().unwrap(), port).await;
    let addr = slow_line(relay, Duration::from_millis(50), 50e6).await;
    let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok").await;
    let health = Arc::new(TrafficHealth::new());
    let (mut app, _bridge) =
        application(Arc::new(tunnel.unwrap()), port, Arc::clone(&health)).await;
    let upload = async {
        app.write_all(&vec![7; SIZE]).await.unwrap();
        app.shutdown().await.unwrap();
        app.read_u64().await.unwrap()
    };
    let arrived = tokio::time::timeout(Duration::from_secs(20), upload).await;
    assert_eq!(arrived.expect("the upload stalled"), SIZE as u64);
    assert_eq!(health.snapshot().tcp_errors, 0);
}

/// An application that only waits for data has to notice that the tunnel is gone.
#[tokio::test]
async fn stopping_the_bridge_closes_waiting_applications() {
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let relay = start_relay("tok", "127.0.0.1:1".parse().unwrap(), port).await;
    let tunnel = Tunnel::connect(&format!("ws://{relay}/tunnel"), "tok").await;
    let tunnel = Arc::new(tunnel.unwrap());
    let (mut app, bridge) = application(tunnel, port, Arc::default()).await;
    app.write_all(b"hello").await.unwrap();
    let (mut target, _) = silent.accept().await.unwrap();
    assert_eq!(target.read(&mut [0; 8]).await.unwrap(), 5);
    bridge.abort();
    let ended = tokio::time::timeout(Duration::from_millis(200), app.read(&mut [0; 8])).await;
    assert!(matches!(ended, Ok(Ok(0) | Err(_))), "{ended:?}");
}

#[tokio::test]
async fn a_refused_connection_is_an_error_and_never_a_success() {
    let relay = start_relay("tok", "127.0.0.1:1".parse().unwrap(), 1).await;
    let tunnel = Tunnel::connect(&format!("ws://{relay}/tunnel"), "tok").await;
    let health = Arc::new(TrafficHealth::new());
    // Port 9 is not one the relay allows.
    let (mut app, _bridge) = application(Arc::new(tunnel.unwrap()), 9, Arc::clone(&health)).await;
    app.write_all(b"hello").await.unwrap();
    let _ = app.read(&mut [0; 8]).await;
    let seen = health.snapshot();
    assert_eq!((seen.tcp_ok, seen.tcp_errors), (0, 1));
}

#[tokio::test]
async fn a_small_request_does_not_wait_behind_a_download() {
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = target.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = target.accept().await {
            tokio::spawn(async move {
                let endless = stream.read_u8().await.unwrap_or_default() == b'L';
                let _ = stream.write_all(&vec![1; 64 * 1024]).await;
                while endless && stream.write_all(&[1; 64 * 1024]).await.is_ok() {}
            });
        }
    });
    let relay = start_relay("tok", "127.0.0.1:1".parse().unwrap(), port).await;
    let addr = slow_line(relay, Duration::from_millis(30), 2e6).await;
    let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok").await;
    let tunnel = Arc::new(tunnel.unwrap());
    let mut large = tunnel.open_tcp("127.0.0.1", port).await.unwrap();
    large.send(b"L").await.unwrap();
    tokio::spawn(async move { while large.recv().await.is_some() {} });
    tokio::time::sleep(Duration::from_secs(3)).await;
    // The line holds four seconds of this download when nothing limits it.
    let started = std::time::Instant::now();
    let mut small = tunnel.open_early("127.0.0.1", port).await.unwrap();
    small.send(b"S").await.unwrap();
    assert!(small.recv().await.is_some());
    assert!(started.elapsed() < Duration::from_millis(1200));
}

/// A DNS answer to `query` with one address that lives `ttl` seconds.
fn dns_answer(query: &[u8], ttl: u8) -> Vec<u8> {
    let mut answer = query.to_vec();
    answer[2] = 0x81;
    answer[3] = 0x80;
    answer[7] = 1;
    answer.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, ttl, 0, 4, 192, 0, 2, 1]);
    answer
}

fn captured(id: u8) -> DnsRequest {
    let mut query = vec![0, id, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    query.extend_from_slice(b"\x07example\x03com\0\0\x01\0\x01");
    let mut packet = vec![0u8; 28];
    packet[0] = 0x45;
    packet[9] = 17;
    packet.extend_from_slice(&query);
    DnsRequest {
        packet,
        query,
        interface: [0, 0],
    }
}

#[tokio::test]
async fn the_same_question_is_asked_once_and_survives_a_reconnect() {
    let stub = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let upstream = stub.local_addr().unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while let Ok((read, peer)) = stub.recv_from(&mut buf).await {
            count.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(50)).await;
            let _ = stub.send_to(&dns_answer(&buf[..read], 2), peer).await;
        }
    });
    let addr = start_relay("tok", upstream, 1).await;
    let cache = Arc::default();
    for ids in [vec![1, 2, 3], vec![4]] {
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok").await;
        let (dns, dns_rx) = mpsc::channel(8);
        let (inject, mut replies) = mpsc::channel(8);
        let bridge = tokio::spawn(bridge::run(
            vec![],
            Arc::new(tunnel.unwrap()),
            Arc::default(),
            dns_rx,
            inject,
            bridge::Shared {
                cache: Arc::clone(&cache),
                ..Default::default()
            },
        ));
        for id in &ids {
            dns.send(captured(*id)).await.unwrap();
        }
        let mut answered = Vec::new();
        for _ in &ids {
            let reply = tokio::time::timeout(Duration::from_secs(5), replies.recv()).await;
            let packet = reply.unwrap().unwrap().packet;
            assert_eq!(packet[packet.len() - 4..], [192, 0, 2, 1]);
            answered.push(packet[29]);
        }
        answered.sort_unstable();
        assert_eq!(answered, ids);
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        if ids == [4] {
            // Close to its end the answer still serves and is fetched afresh.
            tokio::time::sleep(Duration::from_millis(1600)).await;
            dns.send(captured(5)).await.unwrap();
            assert_eq!(replies.recv().await.unwrap().packet[29], 5);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(asked.load(Ordering::Relaxed), 2);
        }
        bridge.abort();
    }
}

#[tokio::test]
async fn early_data_reaches_the_target_and_a_refusal_ends_the_stream() {
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut reader, mut writer) = stream.split();
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            });
        }
    });
    let addr = start_relay("tok", "127.0.0.1:1".parse().unwrap(), port).await;
    let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
        .await
        .unwrap();
    assert!(tunnel.early_data());
    let mut stream = tunnel.open_early("127.0.0.1", port).await.unwrap();
    assert!(!stream.is_open());
    // Everything is on its way before the relay has answered, the end included.
    for part in [b"one ", b"two "] {
        stream.send(part).await.unwrap();
    }
    stream.finish_writing().await;
    let mut echoed = Vec::new();
    while let Some(chunk) = stream.recv().await {
        echoed.extend_from_slice(&chunk);
    }
    assert_eq!(echoed, b"one two ");
    assert_eq!(stream.refused(), None);

    let mut refused = tunnel.open_early("127.0.0.1", 9).await.unwrap();
    refused.send(b"hello").await.unwrap();
    assert_eq!(refused.recv().await, None);
    assert_eq!(refused.refused(), Some("port not allowed"));
}

/// More than any window, in both directions, with small requests in between.
#[tokio::test]
async fn large_transfers_arrive_whole_with_flow_control() {
    large_transfers(8 * 1024 * 1024, false).await;
}

/// The same poured into a mould, which is taken away and put back on the way.
#[tokio::test]
async fn large_transfers_arrive_whole_in_a_mould() {
    large_transfers(8 * 1024 * 1024, true).await;
}

async fn large_transfers(size: usize, shape: bool) {
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut reader, mut writer) = stream.split();
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            });
        }
    });
    let addr = start_relay("tok", "127.0.0.1:1".parse().unwrap(), port).await;
    let tunnel = Arc::new(
        Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
            .await
            .unwrap(),
    );
    let mut large = tunnel.open_tcp("127.0.0.1", port).await.unwrap();
    let block: Vec<u8> = (0..=255).cycle().take(32 * 1024).collect();
    let transfer = async {
        let (mut sent, mut received) = (0, 0);
        while received < size {
            if sent < size && sent - received < 2 * 1024 * 1024 {
                large.send(&block).await.unwrap();
                sent += block.len();
                continue;
            }
            let chunk = large.recv().await.expect("the transfer was cut");
            for (at, byte) in chunk.iter().enumerate().step_by(997) {
                assert_eq!(*byte, ((received + at) % 256) as u8);
            }
            received += chunk.len();
        }
    };
    let small = async {
        for round in 0..20 {
            tunnel.set_shape(shape && round % 8 != 7);
            let mut stream = tunnel.open_early("127.0.0.1", port).await.unwrap();
            stream.send(b"ping").await.unwrap();
            assert_eq!(stream.recv().await.as_deref(), Some(&b"ping"[..]));
            stream.close().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), async {
        tokio::join!(transfer, small)
    })
    .await
    .expect("stalled");
}

#[tokio::test]
async fn udp_dns_then_tcp_stream_over_the_encrypted_tunnel() {
    let stub = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let upstream = stub.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while let Ok((read, peer)) = stub.recv_from(&mut buf).await {
            let mut reply = b"ans:".to_vec();
            reply.extend_from_slice(&buf[..read]);
            let _ = stub.send_to(&reply, peer).await;
        }
    });
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = echo.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(read) = stream.read(&mut buf).await {
                    if read == 0 {
                        break;
                    }
                    let _ = stream.write_all(&buf[..read]).await;
                }
            });
        }
    });
    let addr = start_relay("tok", upstream, echo_port).await;
    let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok")
        .await
        .expect("connect");
    let answer = tunnel.resolve(b"query").await.expect("udp resolve");
    assert_eq!(answer, b"ans:query");

    let mut stream = tunnel
        .open_tcp("127.0.0.1", echo_port)
        .await
        .expect("open tcp after dns");
    stream.send(b"hello").await.expect("send");
    let chunk = tokio::time::timeout(Duration::from_secs(5), stream.recv())
        .await
        .expect("recv timeout")
        .expect("stream closed");
    assert_eq!(chunk, b"hello");
    stream.finish_writing().await;
    tunnel.close();
}

/// What the relay sends in a mould on the real connection: the same amount all the time,
/// whatever the page is, and nothing of it counted as traffic of the user.
#[tokio::test]
async fn a_small_page_and_a_larger_one_look_alike() {
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = target.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = target.accept().await {
            let kilobytes = stream.read_u16().await.unwrap_or_default();
            let _ = stream
                .write_all(&vec![1; usize::from(kilobytes) * 1024])
                .await;
        }
    });
    let relay = start_relay("tok", "127.0.0.1:1".parse().unwrap(), port).await;
    let mut amounts = Vec::new();
    for kilobytes in [20u16, 900] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&seen);
        tokio::spawn(async move {
            let (client, _) = listener.accept().await.unwrap();
            let relay = TcpStream::connect(relay).await.unwrap();
            let (mut from_client, mut to_client) = client.into_split();
            let (mut from_relay, mut to_relay) = relay.into_split();
            tokio::spawn(async move { tokio::io::copy(&mut from_client, &mut to_relay).await });
            let mut buf = vec![0; 64 * 1024];
            while let Ok(read @ 1..) = from_relay.read(&mut buf).await {
                counted.fetch_add(read, Ordering::Relaxed);
                if to_client.write_all(&buf[..read]).await.is_err() {
                    break;
                }
            }
        });
        let tunnel = Tunnel::connect(&format!("ws://{addr}/tunnel"), "tok").await;
        let tunnel = tunnel.unwrap();
        tunnel.set_shape(true);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let before = seen.load(Ordering::Relaxed);
        let mut page = tunnel.open_early("127.0.0.1", port).await.unwrap();
        page.send(&kilobytes.to_be_bytes()).await.unwrap();
        let mut got = 0;
        while let Some(chunk) = page.recv().await {
            got += chunk.len();
        }
        assert_eq!(got, usize::from(kilobytes) * 1024);
        // Until the wave is over; a busy machine takes longer for the same amount.
        let wave = async {
            let mut last = 0;
            while last != seen.load(Ordering::Relaxed) {
                last = seen.load(Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(1_500)).await;
            }
            last - before
        };
        let amount = tokio::time::timeout(Duration::from_secs(60), wave).await;
        amounts.push(amount.expect("the wave never ends"));
        assert!(tunnel.stats().received_bytes < got as u64 + 2_000);
    }
    let [small, large] = amounts[..] else {
        unreachable!()
    };
    // Four seconds at 2.5 MB/s, and a few cells before and after.
    assert!((9_900_000..10_200_000).contains(&small), "{small}");
    assert!(small.abs_diff(large) <= 3 * 4_096, "{small} {large}");
}
