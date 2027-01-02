//! Perde Windows client library.

pub mod app;
pub mod autostart;
pub mod bridge;
pub mod capture;
pub mod config;
pub mod elevation;
pub mod handover;
pub mod health;
pub mod history;
pub mod killswitch;
pub mod map;
pub mod model;
pub mod panel;
pub mod paths;
pub mod programs;
pub mod quota;
pub mod screen;
pub mod sides;
pub mod speed;
pub mod standby;
pub mod text;
pub mod tunnel;
pub mod update;
pub mod watchdog;
pub mod wfp;
pub mod wire;

pub mod tray;
pub mod ui;

/// Test double for the firewall and the watchdog: records what the application
/// asks for, in order, on the current test thread.
#[cfg(test)]
pub(crate) mod trace {
    use crate::killswitch::Policy;
    use std::cell::{Cell, RefCell};

    thread_local! {
        static LOG: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
        static POLICY_WORKS: Cell<bool> = const { Cell::new(true) };
    }

    pub fn begin() {
        LOG.set(Some(Vec::new()));
        POLICY_WORKS.set(true);
    }

    pub fn active() -> bool {
        LOG.with_borrow(Option::is_some)
    }

    pub fn note(entry: &str) {
        LOG.with_borrow_mut(|log| {
            if let Some(log) = log {
                log.push(entry.to_owned());
            }
        });
    }

    pub fn policy(policy: Policy) -> bool {
        note(&format!("{policy:?}"));
        POLICY_WORKS.get()
    }

    pub fn policy_works(works: bool) {
        POLICY_WORKS.set(works);
    }

    /// Entries since the last call.
    pub fn take() -> Vec<String> {
        LOG.with_borrow_mut(|log| log.replace(Vec::new()).unwrap_or_default())
    }
}

/// Client-area width of the main window in logical pixels (docs/DESIGN.md).
pub const WINDOW_WIDTH: i32 = 380;
/// Client-area height of the main window in logical pixels (docs/DESIGN.md).
pub const WINDOW_HEIGHT: i32 = 230;
/// Horizontal padding of the content.
pub const MARGIN: i32 = 24;
/// Height of the primary button.
pub const BUTTON_HEIGHT: i32 = 40;

/// Started by an update while the window was closed: stay in the tray.
pub const TRAY_FLAG: &str = "--tepsi";
/// Started by an update after the user had disconnected: stay disconnected.
pub const OFFLINE_FLAG: &str = "--kopuk";

/// True for the options the window program itself is started with.
#[must_use]
pub fn is_window_option(arg: &str) -> bool {
    [elevation::ELEVATED_FLAG, TRAY_FLAG, OFFLINE_FLAG].contains(&arg)
}

/// Options for the Perde that takes over after an update: what the user left
/// closed or disconnected stays so.
#[must_use]
pub fn successor_args(window_open: bool, wants_connection: bool) -> Vec<&'static str> {
    let mut args = vec![elevation::ELEVATED_FLAG];
    if !window_open {
        args.push(TRAY_FLAG);
    }
    if !wants_connection {
        args.push(OFFLINE_FLAG);
    }
    args
}

/// Start the desktop application and block until it exits.
#[cfg(windows)]
pub fn run() {
    ui::run();
}

/// The saved configuration, or the file a command names.
fn config_for(path: Option<&str>) -> crate::config::Config {
    match path {
        Some(path) => crate::config::load_from(std::path::Path::new(path)),
        None => crate::config::load(),
    }
}

/// Setup's step (`--gorev`): a logon task that an older copy registered must start
/// the installed program instead.
#[must_use]
pub fn renew_startup_task() -> bool {
    autostart::set_execution_enabled(true);
    autostart::renew().is_ok()
}

/// Diagnostic command (`--tani`): connect with the saved configuration once and print
/// the endpoint, negotiated TLS version and cipher, frame counters and padding ratio.
/// Contains no packet content and no token.
pub fn diagnose() {
    let config = crate::config::load();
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
    let config = config_for(config_override);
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
        // Same binding and port choice as the desktop app.
        let (bridge_port, listeners) =
            match crate::bridge::bind_listeners(crate::bridge::DEFAULT_BRIDGE_PORT) {
                Ok(bound) => bound,
                Err(err) => {
                    let err = crate::app::TrafficError::Bridge(err);
                    println!("perde --duman: {err} ({})", err.user_message());
                    return;
                }
            };
        let ports = std::sync::Arc::new(crate::bridge::PortMap::for_port(bridge_port));
        let (dns_tx, dns_rx) = tokio::sync::mpsc::channel(128);
        let (inject_tx, inject_rx) = tokio::sync::mpsc::channel(128);
        let health = std::sync::Arc::new(crate::health::TrafficHealth::new());
        let mut capture = match crate::capture::Capture::start(
            bridge_port,
            crate::capture::OwnLinks {
                tunnel_port: tunnel.local_port(),
                standby: None,
            },
            std::sync::Arc::clone(&ports),
            dns_tx,
            inject_rx,
            std::sync::Arc::clone(&health),
        ) {
            Ok(capture) => capture,
            Err(err) => {
                let err = crate::app::TrafficError::Capture(err);
                println!("perde --duman: {err} ({})", err.user_message());
                return;
            }
        };
        println!("perde --duman: capture running for {seconds}s on bridge port {bridge_port}");
        let bridge_tunnel = std::sync::Arc::clone(&tunnel);
        let bridge = tokio::spawn(async move {
            crate::bridge::run(
                listeners,
                bridge_tunnel,
                ports,
                dns_rx,
                inject_tx,
                crate::bridge::Shared {
                    health,
                    ..Default::default()
                },
            )
            .await;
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

/// Build a DNS query packet for one name and record type.
fn dns_query_packet(id: u16, name: &str, record_type: u16) -> Vec<u8> {
    let mut out = vec![
        (id >> 8) as u8,
        id as u8,
        0x01,
        0x00,
        0x00,
        0x01,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
        0x00,
    ];
    for label in name.split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out.extend_from_slice(&record_type.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out
}

/// Restore the original firewall policy (`--geri-al`). The installer runs this
/// after it stopped Perde, so an upgrade never leaves the internet blocked.
pub fn restore_firewall() -> bool {
    crate::killswitch::set_execution_enabled(true);
    let restored = crate::killswitch::remove_all() & crate::killswitch::clean_legacy();
    println!("perde: firewall restored={restored}");
    restored
}

/// Uninstall cleanup (`--kaldir`): restore the original firewall policy, remove
/// the QUIC rule and the logon task so nothing Perde changed stays behind.
pub fn uninstall_cleanup() {
    crate::autostart::set_execution_enabled(true);
    let _ = crate::autostart::remove();
    restore_firewall();
}

/// DNS diagnostic (`--dns-test`): verifies a small UDP-tunnelled answer and a
/// TCP DNS answer that needs the stream path, both through the tunnel.
pub fn dns_test(config_override: Option<&str>) {
    let config = config_for(config_override);
    if config.server_url.is_empty() || config.token.is_empty() {
        println!("perde --dns-test: config is incomplete");
        return;
    }
    let Ok(runtime) = tokio::runtime::Runtime::new() else {
        println!("perde --dns-test: runtime error");
        return;
    };
    runtime.block_on(async move {
        let tunnel = match crate::tunnel::Tunnel::connect(&config.server_url, &config.token).await {
            Ok(tunnel) => tunnel,
            Err(err) => {
                println!("perde --dns-test: connect failed: {err}");
                return;
            }
        };
        let query = dns_query_packet(0x1234, "example.com", 1);
        match tunnel.resolve(&query).await {
            Ok(answer) => {
                let rcode = answer.get(3).copied().unwrap_or(0xFF) & 0x0F;
                println!(
                    "udp: ok bytes={} rcode={} id={:02x}{:02x}",
                    answer.len(),
                    rcode,
                    answer.first().copied().unwrap_or(0),
                    answer.get(1).copied().unwrap_or(0)
                );
            }
            Err(err) => println!("udp: failed: {err}"),
        }
        // TCP DNS: DNSKEY answers are usually larger than 512 bytes and exercise the stream path.
        let tcp_query = dns_query_packet(0x4321, "cloudflare.com", 48);
        match tunnel.open_tcp("1.1.1.1", 53).await {
            Ok(mut stream) => {
                let mut framed = Vec::with_capacity(2 + tcp_query.len());
                framed.extend_from_slice(&(tcp_query.len() as u16).to_be_bytes());
                framed.extend_from_slice(&tcp_query);
                let result = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                    stream.send(&framed).await.map_err(|err| {
                        eprintln!("perde --dns-test: tcp send: {err}");
                        err
                    })?;
                    let mut response: Vec<u8> = Vec::new();
                    let mut want: Option<usize> = None;
                    while want.is_none_or(|w| response.len() < w) {
                        let Some(chunk) = stream.recv().await else {
                            eprintln!(
                                "perde --dns-test: tcp closed while reading ({} bytes)",
                                response.len()
                            );
                            return Err(crate::tunnel::TunnelError::Closed);
                        };
                        response.extend_from_slice(&chunk);
                        if want.is_none() && response.len() >= 2 {
                            want =
                                Some(u16::from_be_bytes([response[0], response[1]]) as usize + 2);
                        }
                    }
                    Ok::<Vec<u8>, crate::tunnel::TunnelError>(response)
                })
                .await;
                match result {
                    Ok(Ok(response)) => {
                        let rcode = response.get(5).copied().unwrap_or(0xFF) & 0x0F;
                        println!("tcp: ok bytes={} rcode={}", response.len(), rcode);
                    }
                    Ok(Err(err)) => println!("tcp: failed: {err}"),
                    Err(_) => println!("tcp: timed out"),
                }
                stream.close().await;
            }
            Err(err) => println!("tcp: open failed: {err}"),
        }
        tunnel.close();
    });
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let index = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

/// Load test (`--yuk <seconds>`): concurrent web downloads and DNS lookups through
/// the tunnel; reports failures, latency (p50/p95), memory and CPU time.
pub fn load_test(seconds: u64) {
    let config = crate::config::load();
    if config.server_url.is_empty() || config.token.is_empty() {
        println!("perde --yuk: config is incomplete");
        return;
    }
    let Ok(runtime) = tokio::runtime::Runtime::new() else {
        println!("perde --yuk: runtime error");
        return;
    };
    runtime.block_on(async move {
        let tunnel = match crate::tunnel::Tunnel::connect(&config.server_url, &config.token).await {
            Ok(tunnel) => std::sync::Arc::new(tunnel),
            Err(err) => {
                println!("perde --yuk: connect failed: {err}");
                return;
            }
        };
        let addresses = crate::tunnel::resolve_relay_host("example.com").await;
        let Some(ip) = addresses.into_iter().find(std::net::IpAddr::is_ipv4) else {
            println!("perde --yuk: example.com could not be resolved");
            return;
        };
        let started = std::time::Instant::now();
        let deadline = started + std::time::Duration::from_secs(seconds);
        let latencies = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
        let failures = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let dns_latencies = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
        let dns_failures = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let dns_done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut tasks = Vec::new();
        for _ in 0..4 {
            let tunnel = std::sync::Arc::clone(&tunnel);
            let latencies = std::sync::Arc::clone(&latencies);
            let failures = std::sync::Arc::clone(&failures);
            tasks.push(tokio::spawn(async move {
                while std::time::Instant::now() < deadline {
                    let request_start = std::time::Instant::now();
                    let result = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                        let mut stream = tunnel.open_tcp(&ip.to_string(), 80).await?;
                        stream.send(b"GET / HTTP/1.0\r\nHost: example.com\r\n\r\n").await?;
                        let mut received = 0usize;
                        while let Some(chunk) = stream.recv().await {
                            received += chunk.len();
                            if received > 64 * 1024 {
                                break;
                            }
                        }
                        stream.close().await;
                        if received == 0 {
                            return Err(crate::tunnel::TunnelError::Closed);
                        }
                        Ok::<(), crate::tunnel::TunnelError>(())
                    })
                    .await;
                    let elapsed = request_start.elapsed().as_millis() as u64;
                    match result {
                        Ok(Ok(())) => latencies.lock().map(|mut v| v.push(elapsed)).ok(),
                        _ => {
                            failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            None
                        }
                    };
                }
            }));
        }
        for id in 0..4u16 {
            let tunnel = std::sync::Arc::clone(&tunnel);
            let dns_latencies = std::sync::Arc::clone(&dns_latencies);
            let dns_failures = std::sync::Arc::clone(&dns_failures);
            let dns_done = std::sync::Arc::clone(&dns_done);
            tasks.push(tokio::spawn(async move {
                let query = dns_query_packet(0x2000 + id, "example.com", 1);
                while std::time::Instant::now() < deadline {
                    let start = std::time::Instant::now();
                    let result = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        tunnel.resolve(&query),
                    )
                    .await;
                    let elapsed = start.elapsed().as_millis() as u64;
                    dns_done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    match result {
                        Ok(Ok(_)) => {
                            dns_latencies.lock().map(|mut v| v.push(elapsed)).ok();
                        }
                        _ => {
                            dns_failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            }));
        }
        for task in tasks {
            let _ = task.await;
        }
        let mut web = latencies.lock().map_or_else(|_| Vec::new(), |v| v.clone());
        web.sort_unstable();
        let mut dns = dns_latencies.lock().map_or_else(|_| Vec::new(), |v| v.clone());
        dns.sort_unstable();
        let (rss_mb, cpu_seconds) = process_usage();
        let stats = tunnel.stats();
        println!(
            "yuk: seconds={} web_requests={} web_failures={} p50={}ms p95={}ms dns_queries={} dns_failures={} dns_p50={}ms dns_p95={}ms rss={}MB cpu={}s frames_sent={} frames_received={}",
            seconds,
            web.len(),
            failures.load(std::sync::atomic::Ordering::Relaxed),
            percentile(&web, 0.50),
            percentile(&web, 0.95),
            dns_done.load(std::sync::atomic::Ordering::Relaxed),
            dns_failures.load(std::sync::atomic::Ordering::Relaxed),
            percentile(&dns, 0.50),
            percentile(&dns, 0.95),
            rss_mb,
            cpu_seconds,
            stats.frames_sent,
            stats.frames_received
        );
        tunnel.close();
    });
}

/// Working set in MB and CPU time in seconds of this process.
fn process_usage() -> (u64, f64) {
    #[cfg(windows)]
    {
        use std::mem::size_of;
        use windows_sys::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        unsafe {
            let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let rss =
                if GetProcessMemoryInfo(GetCurrentProcess(), &raw mut counters, counters.cb) != 0 {
                    counters.WorkingSetSize as u64 / (1024 * 1024)
                } else {
                    0
                };
            let mut creation = std::mem::zeroed();
            let mut exit = std::mem::zeroed();
            let mut kernel = std::mem::zeroed();
            let mut user = std::mem::zeroed();
            let mut cpu = 0.0f64;
            if GetProcessTimes(
                GetCurrentProcess(),
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            ) != 0
            {
                let ticks = |ft: windows_sys::Win32::Foundation::FILETIME| -> u64 {
                    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
                };
                cpu = (ticks(kernel) + ticks(user)) as f64 / 10_000_000.0;
            }
            (rss, cpu)
        }
    }
    #[cfg(not(windows))]
    {
        (0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_successor_keeps_what_the_user_left() {
        assert_eq!(successor_args(true, true), ["--elevated"]);
        assert_eq!(successor_args(false, true), ["--elevated", "--tepsi"]);
        assert_eq!(
            successor_args(false, false),
            ["--elevated", "--tepsi", "--kopuk"]
        );
        assert!(
            successor_args(false, false)
                .into_iter()
                .all(is_window_option)
        );
        assert!(!is_window_option("--kaldir"));
    }

    /// Perde once shipped as a console program and opened a black window.
    #[test]
    fn the_client_is_a_window_program() {
        assert!(include_str!("main.rs").contains(r#"windows_subsystem = "windows""#));
    }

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
