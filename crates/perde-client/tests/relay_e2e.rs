//! End-to-end test: the real client tunnel against the real relay router over a
//! local WebSocket (no TLS), including UDP DNS and a TCP stream after it.

use perde_client::tunnel::Tunnel;
use perde_relay::{AppState, RelayConfig, router};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

async fn start_relay(token: &str, dns: SocketAddr, extra_port: u16) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = RelayConfig {
        token: token.to_owned(),
        allowed_ports: vec![53, 80, 443, extra_port],
        dns_upstream: dns,
        allow_private_targets: true,
        dns_timeout: Duration::from_millis(500),
    };
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(AppState::new(config))).await;
    });
    addr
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
