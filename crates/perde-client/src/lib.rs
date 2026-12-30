//! Perde Windows client library.

pub mod app;
pub mod auth;
pub mod autostart;
pub mod bridge;
pub mod capture;
pub mod config;
pub mod elevation;
pub mod killswitch;
pub mod model;
pub mod text;
pub mod tunnel;
pub mod update;
pub mod wire;

pub mod tray;
pub mod ui;

/// Client-area width of the main window in logical pixels (docs/DESIGN.md).
pub const WINDOW_WIDTH: i32 = 380;
/// Client-area height of the main window in logical pixels (docs/DESIGN.md).
pub const WINDOW_HEIGHT: i32 = 230;
/// Horizontal padding of the content.
pub const MARGIN: i32 = 24;
/// Height of the primary button.
pub const BUTTON_HEIGHT: i32 = 40;

/// Start the desktop application and block until it exits.
#[cfg(windows)]
pub fn run() {
    ui::run();
}

/// Diagnostic command (`--tani`): connect with the saved configuration once and print
/// the endpoint, negotiated TLS version and cipher, frame counters and padding ratio.
/// Contains no packet content and no token.
pub fn diagnose() {
    let config = crate::config::load_from(&crate::config::config_path());
    if config.server_url.is_empty() || config.token.is_empty() {
        println!("perde --tani: config is incomplete (server_url/token)");
        return;
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            println!("perde --tani: runtime error: {err}");
            return;
        }
    };
    runtime.block_on(async move {
        match crate::tunnel::Tunnel::connect(&config.server_url, &config.token).await {
            Ok(tunnel) => {
                let _ = tunnel
                    .resolve(b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00")
                    .await;
                println!("{}", tunnel.diagnostics());
                tunnel.close();
            }
            Err(err) => println!("perde --tani: connect failed: {err}"),
        }
    });
}

/// Live smoke command (`--duman <seconds>`): connect, start capture and bridge, wait
/// and print the tunnel counters. Used for the Gate 1 field verification; prints the
/// diagnostics line every 5 seconds and exits on its own.
pub fn smoke(seconds: u64, config_override: Option<&str>) {
    let config_path = match config_override {
        Some(path) => std::path::PathBuf::from(path),
        None => crate::config::config_path(),
    };
    let config = crate::config::load_from(&config_path);
    if config.server_url.is_empty() || config.token.is_empty() {
        println!("perde --duman: config is incomplete");
        return;
    }
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            println!("perde --duman: runtime error: {err}");
            return;
        }
    };
    runtime.block_on(async move {
        let tunnel = match crate::tunnel::Tunnel::connect(&config.server_url, &config.token).await {
            Ok(tunnel) => std::sync::Arc::new(tunnel),
            Err(err) => {
                println!("perde --duman: connect failed: {err}");
                return;
            }
        };
        println!("perde --duman: connected: {}", tunnel.diagnostics());
        let mut listeners = Vec::new();
        match tokio::net::TcpListener::bind(("0.0.0.0", crate::bridge::DEFAULT_BRIDGE_PORT)).await {
            Ok(listener) => listeners.push(listener),
            Err(err) => {
                println!("perde --duman: bridge bind failed: {err}");
                return;
            }
        }
        if let Ok(listener) =
            tokio::net::TcpListener::bind(("::", crate::bridge::DEFAULT_BRIDGE_PORT)).await
        {
            listeners.push(listener);
        }
        let ports = std::sync::Arc::new(crate::bridge::PortMap::new());
        let (dns_tx, dns_rx) = tokio::sync::mpsc::unbounded_channel();
        let (inject_tx, inject_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut capture = match crate::capture::Capture::start(
            crate::bridge::DEFAULT_BRIDGE_PORT,
            tunnel.local_port(),
            std::sync::Arc::clone(&ports),
            dns_tx,
            inject_rx,
        ) {
            Ok(capture) => capture,
            Err(err) => {
                println!("perde --duman: capture start failed (administrator required?): {err}");
                return;
            }
        };
        println!(
            "perde --duman: capture running for {seconds}s on bridge port {}",
            crate::bridge::DEFAULT_BRIDGE_PORT
        );
        let bridge_tunnel = std::sync::Arc::clone(&tunnel);
        let bridge = tokio::spawn(async move {
            crate::bridge::run(listeners, bridge_tunnel, ports, dns_rx, inject_tx).await;
        });
        let started = tokio::time::Instant::now();
        let mut next_report = 5u64;
        let mut probe_sent = false;
        while started.elapsed().as_secs() < seconds {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            if !probe_sent && started.elapsed().as_secs() >= 1 {
                probe_sent = true;
                let result = tokio::task::spawn_blocking(|| {
                    let agent: ureq::Agent = ureq::Agent::config_builder()
                        .timeout_global(Some(std::time::Duration::from_secs(15)))
                        .build()
                        .into();
                    match agent.get("https://api.ipify.org").call() {
                        Ok(mut response) => {
                            let body = response.body_mut().read_to_vec().unwrap_or_default();
                            format!("ipify -> {}", String::from_utf8_lossy(&body))
                        }
                        Err(err) => format!("ipify failed: {err}"),
                    }
                })
                .await
                .unwrap_or_else(|err| format!("probe task failed: {err}"));
                println!("perde --duman: {result}");
            }
            if started.elapsed().as_secs() >= next_report {
                println!("perde --duman: {}", tunnel.diagnostics());
                next_report += 5;
            }
        }
        capture.stop();
        bridge.abort();
        println!("perde --duman: done: {}", tunnel.diagnostics());
        tunnel.close();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_constants_follow_design() {
        assert_eq!((WINDOW_WIDTH, WINDOW_HEIGHT), (380, 230));
        assert_eq!(MARGIN, 24);
        assert_eq!(BUTTON_HEIGHT, 40);
        let width = WINDOW_WIDTH;
        let height = WINDOW_HEIGHT;
        let margin = MARGIN;
        let button = BUTTON_HEIGHT;
        assert!(width > 2 * margin);
        assert!(height > button + 2 * margin);
    }
}
