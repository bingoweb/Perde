//! Application state: config, connection model, tunnel lifecycle, auto-start
//! and the kill switch.

use crate::autostart;
use crate::bridge::{self, PortMap};
use crate::capture::Capture;
use crate::config::Config;
use crate::health::TrafficHealth;
use crate::killswitch::{self, KillSwitch};
use crate::model::{ConnectionState, Event, Model};
use crate::tunnel::{Tunnel, TunnelError};
use crate::watchdog;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Delay between automatic connection attempts after a failure.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// Result sent from the background connection task to the UI thread.
pub enum AppEvent {
    Connected(Arc<Tunnel>),
    Failed(String),
}

/// Why web and DNS traffic handling could not start.
#[derive(Debug)]
pub enum TrafficError {
    /// The local bridge listeners could not be bound.
    Bridge(std::io::Error),
    /// The capture layer (WinDivert) could not be started.
    Capture(std::io::Error),
}

impl TrafficError {
    /// Short Turkish line for the window, with the OS error code when there is one.
    #[must_use]
    pub fn user_message(&self) -> String {
        match self {
            Self::Bridge(err) => {
                crate::text::with_os_code(crate::text::ERROR_BRIDGE, err.raw_os_error())
            }
            Self::Capture(err) => match err.raw_os_error() {
                Some(code) if err.kind() != std::io::ErrorKind::Unsupported => {
                    crate::text::with_os_code(crate::text::ERROR_WINDIVERT, Some(code))
                }
                _ => crate::text::ERROR_CAPTURE.to_owned(),
            },
        }
    }
}

impl std::fmt::Display for TrafficError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bridge(err) => write!(f, "bridge bind failed: {err}"),
            Self::Capture(err) => write!(f, "capture start failed: {err}"),
        }
    }
}

/// Short Turkish line for a failed connection attempt.
#[must_use]
pub fn connect_error_text(err: &TunnelError) -> &'static str {
    match err {
        TunnelError::BadUrl(_) => crate::text::ERROR_SERVER_URL,
        TunnelError::AuthFailed => crate::text::ERROR_AUTH,
        TunnelError::Tls(_) => crate::text::ERROR_TLS,
        TunnelError::Protocol(_) | TunnelError::OpenRefused(_) => crate::text::ERROR_PROTOCOL,
        TunnelError::Unresolved
        | TunnelError::Timeout(_)
        | TunnelError::Io(_)
        | TunnelError::WebSocket(_)
        | TunnelError::Closed => crate::text::ERROR_UNREACHABLE,
    }
}

/// Extract the host from a tunnel URL for display (`wss://host:port/path` -> `host`).
#[must_use]
pub fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, tail)| tail);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    host.to_owned()
}

/// True when a failed connection should be attempted again.
#[must_use]
pub fn retry_due(
    now: Instant,
    last_attempt: Option<Instant>,
    state: ConnectionState,
    wants_connected: bool,
    config_complete: bool,
) -> bool {
    wants_connected
        && config_complete
        && state == ConnectionState::Error
        && last_attempt.is_some_and(|at| now.saturating_duration_since(at) >= RETRY_INTERVAL)
}

/// UI-independent application state.
pub struct App {
    config: Config,
    model: Model,
    tunnel: Option<Arc<Tunnel>>,
    runtime: Option<tokio::runtime::Runtime>,
    rx: Receiver<AppEvent>,
    kill_switch: KillSwitch,
    /// Outlives a connection, so known names stay known after a reconnect.
    dns_cache: Arc<std::sync::Mutex<bridge::DnsCache>>,
    wants_connected: bool,
    last_attempt: Option<Instant>,
    last_error: Option<String>,
    traffic: Option<Traffic>,
}

/// Running capture + bridge for the lifetime of one connected tunnel.
struct Traffic {
    capture: Capture,
    bridge: tokio::task::JoinHandle<()>,
    health: Arc<TrafficHealth>,
}

impl App {
    pub fn new(config: Config) -> Self {
        let (_, rx) = channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let mut kill_switch = KillSwitch::new();
        kill_switch.set_enabled(config.kill_switch);
        Self {
            config,
            model: Model::new(),
            tunnel: None,
            runtime: Some(runtime),
            rx,
            kill_switch,
            wants_connected: false,
            last_attempt: None,
            last_error: None,
            dns_cache: Arc::default(),
            traffic: None,
        }
    }

    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Replace the stored configuration (after the settings form was saved).
    pub fn update_config(&mut self, config: Config) {
        let reconnect = self.wants_connected
            && (self.config.server_url != config.server_url || self.config.token != config.token);
        self.kill_switch.set_enabled(config.kill_switch);
        self.config = config;
        if reconnect {
            // The connection stays wanted: block first, then drop the old tunnel.
            self.model.apply(Event::DisconnectRequested);
            self.connect();
        } else {
            self.sync_kill_switch();
        }
    }

    #[must_use]
    pub fn state(&self) -> ConnectionState {
        self.model.state()
    }

    #[must_use]
    pub fn tunnel(&self) -> Option<Arc<Tunnel>> {
        self.tunnel.clone()
    }

    /// Second line of the main window: tunnel facts while connected, the last
    /// error while failed, empty otherwise.
    #[must_use]
    pub fn detail_line(&self) -> String {
        if !self.kill_switch.verified() || killswitch::legacy_left() {
            return crate::text::ERROR_POLICY.to_owned();
        }
        match self.model.state() {
            ConnectionState::Connected => {
                let Some(tunnel) = &self.tunnel else {
                    return String::new();
                };
                let tls = &tunnel.tls_info().version;
                let frames = tunnel.stats().frames_sent;
                format!(
                    "{} · {} · {} çerçeve",
                    url_host(tunnel.endpoint()),
                    tls,
                    frames
                )
            }
            ConnectionState::Error => self.last_error.clone().unwrap_or_default(),
            ConnectionState::Disconnected | ConnectionState::Connecting => String::new(),
        }
    }

    #[must_use]
    pub fn kill_switch(&self) -> KillSwitch {
        self.kill_switch
    }

    fn rt(&self) -> &tokio::runtime::Runtime {
        self.runtime.as_ref().expect("tokio runtime")
    }

    fn config_complete(&self) -> bool {
        !self.config.server_url.is_empty() && !self.config.token.is_empty()
    }

    /// Startup hook: install the logon task when the config is complete, connect,
    /// and block outbound traffic until the tunnel is up.
    pub fn start(&mut self) {
        let _ = autostart::reconcile(self.config.auto_start && self.config_complete());
        // Without the watchdog a crash would leave the kill switch to nobody.
        let _ = watchdog::spawn(std::process::id());
        std::thread::spawn(killswitch::clean_legacy_until_done);
        if self.config_complete() {
            self.connect();
        } else {
            self.sync_kill_switch();
        }
        // Daily signed update check in the background; failures are ignored.
        let runtime = self.rt().handle().clone();
        runtime.spawn(async move {
            let mut last_checked: Option<std::time::SystemTime> = None;
            loop {
                let now = std::time::SystemTime::now();
                if crate::update::check_due(last_checked, now) {
                    last_checked = Some(now);
                    let check = tokio::task::spawn_blocking(|| {
                        crate::update::check_for_update(
                            env!("CARGO_PKG_VERSION"),
                            crate::update::MANIFEST_URL,
                        )
                    })
                    .await;
                    if let Ok(Ok(Some(manifest))) = check {
                        let dir = crate::update::update_dir();
                        let _ = tokio::task::spawn_blocking(move || {
                            crate::update::stage_update(&dir, &manifest)
                        })
                        .await;
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
    }

    fn sync_kill_switch(&mut self) {
        // An unwanted connection is never a reason to block, whatever the last
        // attempt ended with.
        let state = if self.wants_connected {
            self.model.state()
        } else {
            ConnectionState::Disconnected
        };
        watchdog::write_protection(self.kill_switch.enabled() && self.wants_connected);
        self.kill_switch.sync(state);
    }

    /// Start connecting with the saved configuration; ignored while busy.
    pub fn connect(&mut self) {
        self.wants_connected = true;
        self.attempt_connect();
    }

    fn attempt_connect(&mut self) {
        if self.model.state().is_busy() {
            return;
        }
        if !self.config_complete() {
            self.wants_connected = false;
            self.model.apply(Event::ConnectRequested);
            self.last_error = Some(crate::text::ERROR_CONFIG.to_owned());
            self.model.apply(Event::Failed);
            self.sync_kill_switch();
            self.drop_link();
            return;
        }
        self.model.apply(Event::ConnectRequested);
        self.last_error = None;
        self.last_attempt = Some(Instant::now());
        self.sync_kill_switch();
        self.drop_link();
        if !self.kill_switch.verified() {
            self.model.apply(Event::Failed);
            return;
        }
        // A new receiver isolates the current attempt from delayed previous results.
        let (tx, rx) = channel();
        self.rx = rx;
        let url = self.config.server_url.clone();
        let token = self.config.token.clone();
        self.rt().spawn(async move {
            match Tunnel::connect(&url, &token).await {
                Ok(tunnel) => {
                    let _ = tx.send(AppEvent::Connected(Arc::new(tunnel)));
                }
                Err(err) => {
                    let _ = tx.send(AppEvent::Failed(connect_error_text(&err).to_owned()));
                }
            }
        });
    }

    /// Close the tunnel and return to the disconnected state.
    pub fn disconnect(&mut self) {
        self.wants_connected = false;
        self.model.apply(Event::DisconnectRequested);
        self.last_attempt = Some(Instant::now());
        self.sync_kill_switch();
        self.drop_link();
    }

    /// Stop the capture and close the tunnel, if any.
    fn drop_link(&mut self) {
        self.stop_traffic();
        if let Some(tunnel) = self.tunnel.take() {
            tunnel.close();
        }
    }

    /// Label of the primary button. While a connection is wanted the button always
    /// offers the way out, because a failed one keeps the internet blocked.
    #[must_use]
    pub fn button_label(&self) -> &'static str {
        if self.wants_connected {
            crate::text::BUTTON_DISCONNECT
        } else {
            crate::text::BUTTON_CONNECT
        }
    }

    /// Primary button: connect when idle, otherwise stop connecting or disconnect.
    pub fn toggle(&mut self) {
        if self.wants_connected {
            self.disconnect();
        } else {
            self.connect();
        }
    }

    /// Drain background results and schedule retries; returns true when the visible
    /// state changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                AppEvent::Connected(tunnel) => {
                    if self.model.state() == ConnectionState::Connecting {
                        match self.start_traffic(Arc::clone(&tunnel)) {
                            Ok(()) => {
                                self.tunnel = Some(tunnel);
                                self.model.apply(Event::Connected);
                                self.sync_kill_switch();
                                changed = true;
                            }
                            Err(err) => {
                                tunnel.close();
                                self.last_error = Some(err.user_message());
                                self.model.apply(Event::Failed);
                                self.sync_kill_switch();
                                changed = true;
                            }
                        }
                    } else {
                        tunnel.close();
                    }
                }
                AppEvent::Failed(message) => {
                    if self.model.state() == ConnectionState::Connecting {
                        self.stop_traffic();
                        self.last_error = Some(message);
                        self.model.apply(Event::Failed);
                        self.sync_kill_switch();
                        changed = true;
                    }
                }
            }
        }
        // The relay closed the link (or the network dropped): treat it as a failure
        // so the kill switch applies and the retry loop brings the tunnel back.
        let health_failure = self
            .traffic
            .as_ref()
            .and_then(|t| t.health.snapshot().failure_reason);
        if self.model.state() == ConnectionState::Connected
            && (self.tunnel.as_ref().is_none_or(|t| t.is_closed())
                || self
                    .traffic
                    .as_ref()
                    .is_none_or(|t| t.bridge.is_finished() || t.capture.is_finished())
                || health_failure.is_some()
                || !self.kill_switch.verified())
        {
            self.last_attempt = Some(Instant::now());
            self.model.apply(Event::Failed);
            self.sync_kill_switch();
            self.stop_traffic();
            if let Some(tunnel) = self.tunnel.take() {
                tunnel.close();
            }
            self.last_error = Some(
                if health_failure.is_some() {
                    crate::text::ERROR_TRAFFIC
                } else {
                    crate::text::ERROR_LOST
                }
                .to_owned(),
            );
            changed = true;
        }
        if retry_due(
            Instant::now(),
            self.last_attempt,
            self.model.state(),
            self.wants_connected,
            self.config_complete(),
        ) {
            self.attempt_connect();
            changed = true;
        }
        // The user left, but the firewall could not be put back: keep trying.
        if !self.wants_connected
            && !self.kill_switch.verified()
            && self
                .last_attempt
                .is_none_or(|at| at.elapsed() >= RETRY_INTERVAL)
        {
            self.last_attempt = Some(Instant::now());
            self.sync_kill_switch();
        }
        changed
    }

    /// Start capturing web + DNS traffic and bridging it into the tunnel.
    /// Any failure (bridge port busy, capture not permitted) is returned to the
    /// caller, which fails the connection instead of leaking traffic unproxied.
    fn start_traffic(&mut self, tunnel: Arc<Tunnel>) -> Result<(), TrafficError> {
        self.stop_traffic();
        // poll() runs on the UI thread; entering the runtime gives from_std/spawn
        // the reactor context they need.
        let _guard = self.rt().enter();
        let (bridge_port, listeners) =
            bridge::bind_listeners(bridge::DEFAULT_BRIDGE_PORT).map_err(TrafficError::Bridge)?;
        let ports = Arc::new(PortMap::for_port(bridge_port));
        let (dns_tx, dns_rx) = tokio::sync::mpsc::channel(128);
        let (inject_tx, inject_rx) = tokio::sync::mpsc::channel(128);
        let health = Arc::new(TrafficHealth::new());
        let capture = Capture::start(
            bridge_port,
            tunnel.local_port(),
            Arc::clone(&ports),
            dns_tx,
            inject_rx,
            Arc::clone(&health),
        )
        .map_err(TrafficError::Capture)?;
        let bridge_tunnel = Arc::clone(&tunnel);
        let bridge_health = Arc::clone(&health);
        let dns_cache = Arc::clone(&self.dns_cache);
        let bridge = self.rt().spawn(async move {
            bridge::run(
                listeners,
                bridge_tunnel,
                ports,
                dns_rx,
                inject_tx,
                bridge_health,
                dns_cache,
            )
            .await;
        });
        self.traffic = Some(Traffic {
            capture,
            bridge,
            health,
        });
        Ok(())
    }

    fn stop_traffic(&mut self) {
        if let Some(mut traffic) = self.traffic.take() {
            traffic.bridge.abort();
            traffic.capture.stop();
        }
    }

    /// Close the tunnel on exit and remove the firewall rules it created.
    pub fn shutdown(&mut self) -> bool {
        self.wants_connected = false;
        self.drop_link();
        // Only a restored firewall is a clean exit; otherwise the watchdog restores.
        watchdog::write_protection(false);
        let restored = killswitch::remove_all();
        if restored {
            watchdog::mark_clean_exit();
        }
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
        restored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete_config() -> Config {
        Config {
            server_url: "wss://perde.example/tunnel".to_owned(),
            token: "tok".to_owned(),
            ..Config::default()
        }
    }

    #[test]
    fn traffic_errors_name_the_failing_layer_and_os_code() {
        let bridge = TrafficError::Bridge(std::io::Error::from_raw_os_error(10013));
        assert_eq!(
            bridge.user_message(),
            "Yerel köprü açılamadı (hata kodu 10013)."
        );
        let driver = TrafficError::Capture(std::io::Error::from_raw_os_error(5));
        assert_eq!(
            driver.user_message(),
            "WinDivert başlatılamadı (hata kodu 5)."
        );
        let unsupported = TrafficError::Capture(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "capture is only available on Windows",
        ));
        assert_eq!(unsupported.user_message(), crate::text::ERROR_CAPTURE);
    }

    #[test]
    fn missing_config_fails_without_network() {
        let mut app = App::new(Config::default());
        app.connect();
        assert_eq!(app.state(), ConnectionState::Error);
        assert!(app.tunnel().is_none());
        assert!(!app.poll());
        assert_eq!(app.detail_line(), crate::text::ERROR_CONFIG);
    }

    #[test]
    fn detail_line_is_empty_when_idle_and_shows_error_text() {
        let mut app = App::new(Config::default());
        assert_eq!(app.detail_line(), "");
        app.connect();
        assert_eq!(app.state(), ConnectionState::Error);
        assert_eq!(app.detail_line(), crate::text::ERROR_CONFIG);
        app.disconnect();
        assert_eq!(app.detail_line(), "");
    }

    #[test]
    fn button_offers_a_way_out_while_a_connection_is_wanted() {
        let mut app = App::new(complete_config());
        assert_eq!(app.button_label(), crate::text::BUTTON_CONNECT);
        app.toggle();
        assert_eq!(app.state(), ConnectionState::Connecting);
        assert_eq!(app.button_label(), crate::text::BUTTON_DISCONNECT);
        // A failed attempt keeps retrying, so the button still disconnects.
        app.model.apply(Event::Failed);
        assert_eq!(app.button_label(), crate::text::BUTTON_DISCONNECT);
        app.toggle();
        assert_eq!(app.state(), ConnectionState::Disconnected);
        assert_eq!(app.button_label(), crate::text::BUTTON_CONNECT);
    }

    #[test]
    fn an_incomplete_config_never_asks_for_protection() {
        let mut app = App::new(Config::default());
        app.connect();
        assert_eq!(app.state(), ConnectionState::Error);
        assert_eq!(app.button_label(), crate::text::BUTTON_CONNECT);
    }

    #[test]
    fn connection_errors_are_turkish_and_name_the_remedy() {
        assert_eq!(
            connect_error_text(&TunnelError::AuthFailed),
            "Tünel anahtarı kabul edilmedi. Ayarlar'dan düzeltin."
        );
        assert_eq!(
            connect_error_text(&TunnelError::Unresolved),
            connect_error_text(&TunnelError::Timeout("connect"))
        );
        assert_eq!(
            connect_error_text(&TunnelError::BadUrl("missing host")),
            crate::text::ERROR_SERVER_URL
        );
    }

    #[test]
    fn url_host_strips_scheme_port_and_path() {
        assert_eq!(url_host("wss://perde.example/tunnel"), "perde.example");
        assert_eq!(url_host("wss://perde.example:9443/tunnel"), "perde.example");
        assert_eq!(url_host("wss://perde.example"), "perde.example");
        assert_eq!(url_host("bare"), "bare");
    }

    #[test]
    fn disconnect_when_idle_is_harmless() {
        let mut app = App::new(Config::default());
        app.disconnect();
        assert_eq!(app.state(), ConnectionState::Disconnected);
    }

    #[test]
    fn update_config_keeps_values() {
        let mut app = App::new(Config::default());
        let config = complete_config();
        let _ = config;
        app.update_config(config.clone());
        assert_eq!(app.config(), &config);
    }

    #[test]
    fn retry_is_due_only_for_failed_wanted_complete_requests_after_five_seconds() {
        let now = Instant::now();
        let old = now - RETRY_INTERVAL - Duration::from_millis(1);
        let fresh = now - Duration::from_secs(1);
        assert!(retry_due(
            now,
            Some(old),
            ConnectionState::Error,
            true,
            true
        ));
        assert!(!retry_due(
            now,
            Some(fresh),
            ConnectionState::Error,
            true,
            true
        ));
        assert!(!retry_due(
            now,
            Some(old),
            ConnectionState::Connected,
            true,
            true
        ));
        assert!(!retry_due(
            now,
            Some(old),
            ConnectionState::Connecting,
            true,
            true
        ));
        assert!(!retry_due(
            now,
            Some(old),
            ConnectionState::Disconnected,
            true,
            true
        ));
        assert!(!retry_due(
            now,
            Some(old),
            ConnectionState::Error,
            false,
            true
        ));
        assert!(!retry_due(
            now,
            Some(old),
            ConnectionState::Error,
            true,
            false
        ));
        assert!(!retry_due(now, None, ConnectionState::Error, true, true));
        assert_eq!(RETRY_INTERVAL, Duration::from_secs(5));
    }

    #[test]
    fn start_brings_up_the_watchdog_and_blocks_before_connecting() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        app.start();
        assert_eq!(crate::trace::take(), ["watchdog", "wanted", "Block"]);
    }

    #[test]
    fn a_failed_restore_after_disconnect_is_retried() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        app.connect();
        crate::trace::policy_works(false);
        app.disconnect();
        crate::trace::take();
        app.poll();
        assert!(crate::trace::take().is_empty(), "too early");
        crate::trace::policy_works(true);
        app.last_attempt = Some(Instant::now() - RETRY_INTERVAL);
        app.poll();
        assert_eq!(crate::trace::take(), ["unwanted", "Open"]);
        app.last_attempt = Some(Instant::now() - RETRY_INTERVAL);
        app.poll();
        assert!(crate::trace::take().is_empty(), "already restored");
    }

    #[test]
    fn new_server_settings_never_open_the_firewall_in_between() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        app.connect();
        app.model.apply(Event::Connected);
        app.sync_kill_switch();
        crate::trace::take();
        app.update_config(Config {
            token: "other".to_owned(),
            ..complete_config()
        });
        assert_eq!(app.state(), ConnectionState::Connecting);
        assert_eq!(crate::trace::take(), ["wanted", "Block"]);
    }

    #[test]
    fn exit_is_clean_only_after_the_firewall_was_restored() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        assert!(app.shutdown());
        assert_eq!(crate::trace::take(), ["unwanted", "Open", "clean"]);
        let mut app = App::new(complete_config());
        crate::trace::policy_works(false);
        assert!(!app.shutdown());
        assert_eq!(crate::trace::take(), ["unwanted", "Open"]);
    }

    #[test]
    fn kill_switch_stays_off_when_execution_is_disabled() {
        let mut app = App::new(complete_config());
        // Without the desktop entry point enabling execution, sync does not touch
        // the firewall, so the applied flag stays false.
        app.start();
        assert_eq!(app.state(), ConnectionState::Connecting);
        assert!(!app.kill_switch().applied());
        app.disconnect();
        assert_eq!(app.state(), ConnectionState::Disconnected);
        assert!(!app.kill_switch().applied());
        app.shutdown();
    }
}
