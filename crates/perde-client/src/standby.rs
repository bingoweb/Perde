//! A second connection to the relay, made when the one in use falls silent.
//!
//! Silence can be a dead line or a short hiccup. Giving the tunnel up at once would
//! cut every open page and download for a hiccup, so the old and a new connection
//! race: whichever answers first is used.

use crate::tunnel::Tunnel;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use tokio::net::TcpSocket;

/// Silence after which a second connection is tried.
pub const PATIENCE: Duration = Duration::from_millis(900);
/// A line that keeps recovering by itself earns this much at most.
const MAX_PATIENCE: Duration = Duration::from_secs(4);
/// How long that lasts without another recovery.
const CALM: Duration = Duration::from_secs(60);
/// Pause between two attempts.
const PAUSE: Duration = Duration::from_millis(250);

/// Watches one tunnel and holds the local port kept free for its successor.
pub struct Standby {
    url: String,
    token: String,
    server: SocketAddr,
    port: u16,
    /// Holds the port while no attempt uses it.
    held: Option<TcpSocket>,
    attempt: Option<Receiver<Tunnel>>,
    attempt_limit: Duration,
    ended: Option<Instant>,
    patience: Duration,
    recovered: Instant,
}

/// The patience after a line recovered by itself.
#[must_use]
pub fn more_patience(patience: Duration) -> Duration {
    (patience * 2).min(MAX_PATIENCE)
}

/// The patience that is left `since` the last recovery.
fn patience_left(patience: Duration, since: Duration) -> Duration {
    if since < CALM { patience } else { PATIENCE }
}

/// A socket on `port` (0 = any) that frees the port at once when it is closed.
fn bind(server: SocketAddr, port: u16) -> std::io::Result<TcpSocket> {
    let (socket, any): (_, IpAddr) = if server.is_ipv4() {
        (TcpSocket::new_v4()?, Ipv4Addr::UNSPECIFIED.into())
    } else {
        (TcpSocket::new_v6()?, Ipv6Addr::UNSPECIFIED.into())
    };
    socket.set_zero_linger()?;
    socket.bind((any, port).into())?;
    Ok(socket)
}

impl Standby {
    pub fn new(
        tunnel: &Tunnel,
        url: &str,
        token: &str,
        patience: Duration,
    ) -> std::io::Result<Self> {
        let server = tunnel.server();
        let held = bind(server, 0)?;
        Ok(Self {
            url: url.to_owned(),
            token: token.to_owned(),
            server,
            port: held.local_addr()?.port(),
            held: Some(held),
            attempt: None,
            // Three times what this line needed last time.
            attempt_limit: (tunnel.setup_time() * 3)
                .clamp(Duration::from_millis(1500), Duration::from_secs(8)),
            ended: None,
            patience,
            recovered: Instant::now(),
        })
    }

    /// Local port and relay address the capture has to leave alone.
    #[must_use]
    pub fn link(&self) -> (u16, IpAddr) {
        (self.port, self.server.ip())
    }

    /// Look after `tunnel`; returns its successor once that is ready and the tunnel
    /// is still silent. Called several times a second.
    pub fn poll(
        &mut self,
        tunnel: &Tunnel,
        runtime: &tokio::runtime::Handle,
    ) -> Option<Arc<Tunnel>> {
        self.patience = patience_left(self.patience, self.recovered.elapsed());
        let silent = tunnel.unanswered() >= self.patience;
        if let Some(attempt) = &self.attempt {
            match attempt.try_recv() {
                Ok(successor) if silent => return Some(Arc::new(successor)),
                Ok(_) => {
                    self.patience = more_patience(self.patience);
                    self.recovered = Instant::now();
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {}
            }
            self.attempt = None;
            self.ended = Some(Instant::now());
        }
        let _guard = runtime.enter();
        if self.held.is_none() {
            self.held = bind(self.server, self.port).ok();
        }
        if silent
            && self.ended.is_none_or(|at| at.elapsed() >= PAUSE)
            && let Some(socket) = self.held.take()
        {
            let (tx, rx) = channel();
            let (url, token, server) = (self.url.clone(), self.token.clone(), self.server);
            let limit = self.attempt_limit;
            runtime.spawn(async move {
                let connecting = Tunnel::connect_from(socket, server, &url, &token);
                if let Ok(Ok(tunnel)) = tokio::time::timeout(limit, connecting).await {
                    let _ = tx.send(tunnel);
                }
            });
            self.attempt = Some(rx);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patience_grows_with_recoveries_and_wears_off() {
        let twice = more_patience(more_patience(PATIENCE));
        assert_eq!(more_patience(PATIENCE), PATIENCE * 2);
        assert_eq!(more_patience(twice), MAX_PATIENCE);
        assert_eq!(patience_left(twice, Duration::from_secs(59)), twice);
        assert_eq!(patience_left(twice, CALM), PATIENCE);
    }
}
