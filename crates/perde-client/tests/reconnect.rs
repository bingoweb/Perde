//! Lost connections: how fast a tunnel is replaced, and that a hiccup costs nothing.

use perde_client::standby::{PATIENCE, Standby};
use perde_client::tunnel::Tunnel;
use perde_relay::{AppState, RelayConfig, router};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The time the user waits at most, the 100 ms steps of the window included.
const LIMIT: Duration = Duration::from_secs(3);

/// The line between client and relay. A stalled connection stays open and says
/// nothing, like one whose network has gone away.
#[derive(Default)]
struct Line {
    paused: AtomicBool,
    /// Connections made before this one never move again.
    dead_before: AtomicUsize,
    made: AtomicUsize,
}

impl Line {
    async fn start(self: &Arc<Self>, relay: SocketAddr) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let line = Arc::clone(self);
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let number = line.made.fetch_add(1, Ordering::Relaxed);
                let relay = TcpStream::connect(relay).await.unwrap();
                let (client_read, client_write) = client.into_split();
                let (relay_read, relay_write) = relay.into_split();
                for (mut from, mut to) in [(client_read, relay_write), (relay_read, client_write)] {
                    let line = Arc::clone(&line);
                    tokio::spawn(async move {
                        let mut buf = vec![0; 16 * 1024];
                        while let Ok(read @ 1..) = from.read(&mut buf).await {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            while line.paused.load(Ordering::Relaxed)
                                || number < line.dead_before.load(Ordering::Relaxed)
                            {
                                tokio::time::sleep(Duration::from_millis(5)).await;
                            }
                            if to.write_all(&buf[..read]).await.is_err() {
                                break;
                            }
                        }
                    });
                }
            }
        });
        addr
    }

    fn kill_open_connections(&self) {
        let made = self.made.load(Ordering::Relaxed);
        self.dead_before.store(made, Ordering::Relaxed);
    }
}

struct Setup {
    line: Arc<Line>,
    tunnel: Arc<Tunnel>,
    standby: Standby,
    echo: u16,
}

async fn setup() -> Setup {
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
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = listener.local_addr().unwrap();
    let config = RelayConfig {
        token: "tok".to_owned(),
        allowed_ports: vec![port],
        dns_upstream: "127.0.0.1:1".parse().unwrap(),
        dns_fallback: None,
        allow_private_targets: true,
        dns_timeout: Duration::from_millis(500),
    };
    tokio::spawn(async move {
        let _ = axum::serve(listener, router(AppState::new(config))).await;
    });
    let line = Arc::new(Line::default());
    let url = format!("ws://{}/tunnel", line.start(relay).await);
    let tunnel = Arc::new(Tunnel::connect(&url, "tok").await.unwrap());
    let standby = Standby::new(&tunnel, &url, "tok", PATIENCE).unwrap();
    Setup {
        line,
        tunnel,
        standby,
        echo: port,
    }
}

impl Setup {
    /// What the window does ten times a second.
    async fn successor_within(&mut self, limit: Duration) -> Option<Arc<Tunnel>> {
        let started = Instant::now();
        while started.elapsed() < limit {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let runtime = tokio::runtime::Handle::current();
            if let Some(successor) = self.standby.poll(&self.tunnel, &runtime) {
                println!("replaced after {} ms", started.elapsed().as_millis());
                return Some(successor);
            }
        }
        None
    }

    async fn echoes(&self, tunnel: &Tunnel) {
        let mut stream = tunnel.open_early("127.0.0.1", self.echo).await.unwrap();
        stream.send(b"ping").await.unwrap();
        assert_eq!(stream.recv().await.as_deref(), Some(&b"ping"[..]));
    }
}

#[tokio::test]
async fn a_dead_line_is_replaced_within_three_seconds() {
    let mut setup = setup().await;
    setup.echoes(&setup.tunnel).await;
    setup.line.kill_open_connections();
    let successor = setup.successor_within(LIMIT).await.expect("no successor");
    setup.echoes(&successor).await;
    // The successor has one of its own, and it runs on the port kept free for it.
    assert_eq!(successor.local_port(), setup.standby.link().0);
}

#[tokio::test]
async fn a_network_that_comes_back_is_used_within_three_seconds() {
    let mut setup = setup().await;
    setup.echoes(&setup.tunnel).await;
    setup.line.paused.store(true, Ordering::Relaxed);
    assert!(
        setup
            .successor_within(Duration::from_secs(6))
            .await
            .is_none()
    );
    setup.line.kill_open_connections();
    setup.line.paused.store(false, Ordering::Relaxed);
    let successor = setup.successor_within(LIMIT).await.expect("no successor");
    setup.echoes(&successor).await;
}

#[tokio::test]
async fn a_hiccup_does_not_cut_what_is_open() {
    let mut setup = setup().await;
    let mut open = setup
        .tunnel
        .open_tcp("127.0.0.1", setup.echo)
        .await
        .unwrap();
    for _ in 0..2 {
        setup.line.paused.store(true, Ordering::Relaxed);
        open.send(b"late").await.unwrap();
        assert!(
            setup
                .successor_within(Duration::from_millis(2500))
                .await
                .is_none()
        );
        setup.line.paused.store(false, Ordering::Relaxed);
        assert!(setup.successor_within(LIMIT).await.is_none());
        assert_eq!(open.recv().await.as_deref(), Some(&b"late"[..]));
    }
    assert!(
        setup.line.made.load(Ordering::Relaxed) > 1,
        "nothing was tried"
    );
    setup.echoes(&setup.tunnel).await;
}

#[tokio::test]
async fn an_idle_line_needs_no_second_connection() {
    let mut setup = setup().await;
    assert!(
        setup
            .successor_within(Duration::from_secs(12))
            .await
            .is_none()
    );
    assert_eq!(setup.line.made.load(Ordering::Relaxed), 1);
    assert!(!setup.tunnel.is_closed());
}
