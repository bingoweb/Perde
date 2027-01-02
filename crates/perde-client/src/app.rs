//! Application state: config, connection model, tunnel lifecycle, auto-start
//! and the kill switch.

use crate::autostart;
use crate::bridge::{self, PortMap};
use crate::capture::{Capture, OwnLinks};
use crate::config::Config;
use crate::health::TrafficHealth;
use crate::history::{self, History, Totals};
use crate::killswitch::{self, KillSwitch};
use crate::map::Map;
use crate::model::{ConnectionState, Event, Model};
use crate::quota::Quota;
use crate::sides::{Inside, Look};
use crate::standby::{self, Standby};
use crate::tunnel::{Tunnel, TunnelError};
use crate::watchdog;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Delay between attempts to put the firewall back after a disconnect.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// A connection that held this long was a working one.
const STABLE_AFTER: Duration = Duration::from_secs(10);

/// Time for the connections of applications to close before the capture stops.
const CLOSING: Duration = Duration::from_millis(200);

/// A line that needed no replacement for this long is a steady one.
const STEADY_AFTER: Duration = Duration::from_secs(60);

/// Delay before the next connection attempt, counted from the start of the last one:
/// none after a working connection was lost, then short, so that a network that
/// comes back is used within seconds.
#[must_use]
pub fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(u64::from(failures.min(2)))
}

/// Result sent from the background connection task to the UI thread.
pub enum AppEvent {
    Connected(Arc<Tunnel>),
    Failed(String),
}

/// How an attempt to hand over to an installed update ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// The successor runs; this process has to end.
    Done,
    /// The block could not be put in place, so nothing was started.
    Postponed,
    /// The successor did not start.
    Failed,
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
        TunnelError::NameKey | TunnelError::Tls(_) => crate::text::ERROR_TLS,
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
    delay: Duration,
) -> bool {
    wants_connected
        && config_complete
        && state == ConnectionState::Error
        && last_attempt.is_some_and(|at| now.saturating_duration_since(at) >= delay)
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
    /// Attempts since a connection last held.
    failures: u32,
    connected_at: Option<Instant>,
    /// Silence the next tunnel is allowed before it gets a rival.
    patience: Duration,
    traffic: Option<Traffic>,
    /// What the programs send through the tunnel, for the page that shows it.
    inside: Arc<Inside>,
    look: Option<Look>,
    map: Option<Map>,
    /// Set by the update check once a newer release is downloaded.
    update_staged: Arc<AtomicBool>,
    history: History,
    quota: Quota,
    /// Connections made so far: tells their counters apart.
    links: u64,
    /// A release that did not start is not tried again by this process.
    update_rejected: Arc<std::sync::Mutex<Option<String>>>,
}

/// Running capture + bridge for the lifetime of one connected tunnel.
struct Traffic {
    capture: Capture,
    bridge: tokio::task::JoinHandle<()>,
    health: Arc<TrafficHealth>,
    /// Missing only when no local port was left for it.
    standby: Option<Standby>,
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
            failures: 0,
            connected_at: None,
            patience: standby::PATIENCE,
            traffic: None,
            inside: Arc::default(),
            look: None,
            map: None,
            quota: Quota::default(),
            update_staged: Arc::default(),
            history: history::load(
                &history::path(),
                env!("CARGO_PKG_VERSION"),
                history::unix_now(),
            ),
            links: 0,
            update_rejected: Arc::default(),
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
        if let Some(tunnel) = &self.tunnel {
            tunnel.set_shape(self.config.shape);
        }
        if reconnect {
            // The connection stays wanted: block first, then drop the old tunnel.
            self.quota.forget();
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
        if !self.config.server_url.is_empty() && self.config.token.is_empty() {
            return crate::text::ERROR_CONFIG.to_owned();
        }
        match self.model.state() {
            ConnectionState::Connected => {
                let Some(tunnel) = &self.tunnel else {
                    return String::new();
                };
                // The library calls the version "TLSv1_3".
                let tls = tunnel.tls_info().version.replace("TLSv", "TLS ");
                format!(
                    "{} · {}",
                    url_host(tunnel.endpoint()),
                    tls.replace('_', ".")
                )
            }
            ConnectionState::Error => self.last_error.clone().unwrap_or_default(),
            ConnectionState::Disconnected | ConnectionState::Connecting => String::new(),
        }
    }

    #[must_use]
    pub fn history(&self) -> &History {
        &self.history
    }

    /// Count what passed since the last look; called about once a second.
    pub fn observe(&mut self, now: u64) {
        let stats = self.tunnel.as_ref().map(|tunnel| tunnel.stats());
        let blocked = self.traffic.as_ref().map(|t| t.health.blocked());
        let totals = stats.map(|stats| Totals {
            down: stats.received_bytes,
            up: stats.payload_bytes.saturating_sub(stats.received_bytes),
            blocked: blocked.unwrap_or_default(),
        });
        let link = if totals.is_some() { self.links } else { 0 };
        self.history.tick(
            now,
            self.model.state(),
            self.wants_connected,
            link,
            totals.unwrap_or_default(),
        );
        if self.model.state().is_connected()
            && let (Some(tunnel), Some(runtime)) = (&self.tunnel, &self.runtime)
        {
            self.quota.ask(now, tunnel, runtime.handle());
        }
    }

    /// What the server has used of its month.
    #[must_use]
    pub fn quota(&self) -> &Quota {
        &self.quota
    }

    /// The percentage of the quota to warn about, once for each limit.
    pub fn quota_warning(&mut self) -> Option<u64> {
        self.quota.warning()
    }

    pub fn save_history(&self) {
        history::save(&history::path(), &self.history);
    }

    /// Start or end comparing what the provider sees with what really happens.
    pub fn compare(&mut self, on: bool) {
        if on != self.look.is_some() {
            // Both read the same counters, so one ends before the other begins.
            self.look = None;
            if on {
                self.map = None;
                self.look = Some(Look::open(&self.inside));
            }
        }
    }

    /// Start or end following which program talks to which place.
    pub fn follow_map(&mut self, on: bool) {
        if on != self.map.is_some() {
            self.map = None;
            if on {
                self.look = None;
                self.map = Some(Map::open(&self.inside, &self.config.places));
            }
        }
    }

    /// Programs and places since the map was opened, while it is.
    #[must_use]
    pub fn mapped(&mut self) -> Option<String> {
        Some(self.map.as_mut()?.message(&self.dns_cache))
    }

    /// Nobody is looking any more.
    pub fn stop_looking(&mut self) {
        self.look = None;
        self.map = None;
    }

    /// What happened on both sides since the last call, while someone compares.
    #[must_use]
    pub fn comparison(&self) -> Option<String> {
        let relay = self.tunnel.as_ref().map(|tunnel| tunnel.server().ip());
        Some(self.look.as_ref()?.message(relay, &self.dns_cache))
    }

    /// True when the present attempt follows a failed one or a lost connection.
    #[must_use]
    pub fn trying_again(&self) -> bool {
        self.wants_connected
            && !self.model.state().is_connected()
            && (self.failures > 0
                || self.last_error.is_some()
                || self.model.state() == ConnectionState::Error
                || self.history.is_lost())
    }

    /// What the user should know besides the state; empty when all is well.
    #[must_use]
    pub fn problem(&self) -> String {
        let policy = !self.kill_switch.verified() || killswitch::legacy_left();
        if self.model.state().is_connected() && !policy {
            return String::new();
        }
        self.detail_line()
    }

    #[must_use]
    pub fn runtime(&self) -> Option<tokio::runtime::Handle> {
        self.runtime.as_ref().map(|rt| rt.handle().clone())
    }

    #[must_use]
    pub fn kill_switch(&self) -> KillSwitch {
        self.kill_switch
    }

    fn rt(&self) -> &tokio::runtime::Runtime {
        self.runtime.as_ref().expect("tokio runtime")
    }

    /// A logon task follows the setting and a set-up server, not the token: losing
    /// the token file must not stop Perde from starting with Windows.
    fn wants_autostart(&self) -> bool {
        self.config.auto_start && !self.config.server_url.is_empty()
    }

    fn config_complete(&self) -> bool {
        !self.config.server_url.is_empty() && !self.config.token.is_empty()
    }

    /// Startup hook: install the logon task when the config is complete, connect,
    /// and block outbound traffic until the tunnel is up. With `connect` false the
    /// client stays as the user left it before an update: disconnected.
    pub fn start(&mut self, connect: bool) {
        let _ = autostart::reconcile(self.wants_autostart());
        // Without the watchdog a crash would leave the kill switch to nobody.
        let _ = watchdog::spawn(std::process::id());
        std::thread::spawn(killswitch::clean_legacy_until_done);
        if connect && self.config_complete() {
            self.connect();
        } else {
            self.sync_kill_switch();
        }
        // Signed update check in the background; the window installs what it
        // downloads. One that could not be installed is fetched again later.
        let staged = Arc::clone(&self.update_staged);
        let rejected = Arc::clone(&self.update_rejected);
        let runtime = self.rt().handle().clone();
        runtime.spawn(async move {
            let mut last_checked: Option<std::time::SystemTime> = None;
            loop {
                let now = std::time::SystemTime::now();
                if !staged.load(Ordering::Acquire) && crate::update::check_due(last_checked, now) {
                    last_checked = Some(now);
                    let skip = rejected.lock().ok().and_then(|version| version.clone());
                    let done = tokio::task::spawn_blocking(move || {
                        let found = crate::update::check_for_update(
                            env!("CARGO_PKG_VERSION"),
                            crate::update::MANIFEST_URL,
                        );
                        // No word when the release cannot be asked for: that is
                        // the ordinary state of a computer that is offline.
                        match found {
                            Ok(Some(release)) if skip.as_deref() != Some(release.version()) => {
                                let dir = crate::update::update_dir();
                                crate::update::stage_update(&dir, &release)
                                    .inspect_err(|err| crate::update::note_failure(err))
                                    .is_ok()
                            }
                            _ => false,
                        }
                    })
                    .await;
                    if matches!(done, Ok(true)) {
                        staged.store(true, Ordering::Release);
                    }
                }
                // Short steps: after the computer slept, the check is soon due.
                tokio::time::sleep(std::time::Duration::from_mins(1)).await;
            }
        });
    }

    /// True once, when a downloaded release waits to be installed. While the
    /// user is `busy` it keeps waiting.
    pub fn take_update(&self, busy: bool) -> bool {
        !busy && self.update_staged.swap(false, Ordering::AcqRel)
    }

    /// Never install `version` again in this process, not even one the check
    /// downloaded once more in the meantime.
    pub fn reject_update(&self, version: String) {
        if let Ok(mut rejected) = self.update_rejected.lock() {
            *rejected = Some(version);
        }
        self.update_staged.store(false, Ordering::Release);
    }

    /// Whether the user wants to be connected, established or not.
    #[must_use]
    pub fn wants_connection(&self) -> bool {
        self.wants_connected
    }

    /// Give way to an installed update, started by `successor`. When it cannot
    /// take over, `revert` puts this version back and the client carries on.
    pub fn switch_to_update(
        &mut self,
        successor: impl FnOnce() -> bool,
        revert: impl FnOnce(),
    ) -> Switch {
        if !self.hand_over() {
            revert();
            return Switch::Postponed;
        }
        if successor() {
            self.release();
            return Switch::Done;
        }
        // Before connecting again: the block permits the program at its own path.
        revert();
        self.take_back();
        Switch::Failed
    }

    /// Make way for the updated Perde: the capture and the tunnel close and, while
    /// a connection is wanted, the block stays until the new one connects. False
    /// when that block could not be put in place.
    fn hand_over(&mut self) -> bool {
        if self.wants_connected {
            self.model.apply(Event::Failed);
            self.model.apply(Event::ConnectRequested);
            self.sync_kill_switch();
            if !self.kill_switch.verified() {
                self.fail_attempt();
                return false;
            }
        }
        self.drop_link();
        true
    }

    /// The updated Perde did not start: it may have changed the filters, so set
    /// them again and connect.
    fn take_back(&mut self) {
        self.kill_switch.forget();
        if self.wants_connected {
            self.model.apply(Event::Failed);
            self.connect();
        } else {
            self.sync_kill_switch();
        }
    }

    /// The updated Perde runs: tell the watchdog to leave the block to it.
    fn release(&mut self) {
        watchdog::mark_clean_exit();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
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
        self.failures = 0;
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
        // While the block is not in place, a capture that still runs is what keeps
        // web traffic from leaving outside the tunnel.
        if !self.kill_switch.verified() {
            self.fail_attempt();
            return;
        }
        self.drop_link();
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

    /// Note a failed attempt; the retry loop makes the next one.
    fn fail_attempt(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.model.apply(Event::Failed);
    }

    /// Carry web and DNS traffic through a tunnel that was just made.
    fn adopt(&mut self, tunnel: Arc<Tunnel>) {
        match self.start_traffic(Arc::clone(&tunnel)) {
            Ok(()) => {
                self.tunnel = Some(tunnel);
                self.links += 1;
                self.connected_at = Some(Instant::now());
                self.model.apply(Event::Connected);
                self.sync_kill_switch();
            }
            Err(err) => {
                tunnel.close();
                self.last_error = Some(err.user_message());
                self.fail_attempt();
                self.sync_kill_switch();
            }
        }
    }

    /// Replace a silent tunnel by its successor. The capture restarts, so the kill
    /// switch blocks in between, as after any lost connection.
    fn replace_tunnel(&mut self, successor: Arc<Tunnel>) {
        self.model.apply(Event::Failed);
        self.model.apply(Event::ConnectRequested);
        self.sync_kill_switch();
        self.last_attempt = Some(Instant::now());
        if !self.kill_switch.verified() {
            successor.close();
            self.fail_attempt();
            return;
        }
        // A line that keeps dying soon after a change gets more time to recover.
        let young = self
            .connected_at
            .is_none_or(|at| at.elapsed() < STEADY_AFTER);
        self.patience = if young {
            standby::more_patience(self.patience)
        } else {
            standby::PATIENCE
        };
        self.drop_link();
        self.adopt(successor);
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
            #[cfg(test)]
            crate::trace::note("drop");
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
                        self.adopt(tunnel);
                        changed = true;
                    } else {
                        tunnel.close();
                    }
                }
                AppEvent::Failed(message) => {
                    if self.model.state() == ConnectionState::Connecting {
                        self.stop_traffic();
                        self.last_error = Some(message);
                        self.fail_attempt();
                        self.sync_kill_switch();
                        changed = true;
                    }
                }
            }
        }
        let runtime = self.rt().handle().clone();
        if self.model.state() == ConnectionState::Connected
            && let (Some(tunnel), Some(traffic)) = (&self.tunnel, &mut self.traffic)
            && let Some(standby) = &mut traffic.standby
            && let Some(successor) = standby.poll(tunnel, &runtime)
        {
            self.replace_tunnel(successor);
            changed = true;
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
            // A connection that keeps breaking right away is not retried in a rush.
            if self
                .connected_at
                .is_some_and(|at| at.elapsed() >= STABLE_AFTER)
            {
                self.failures = 0;
            } else {
                self.failures = self.failures.saturating_add(1);
            }
            self.model.apply(Event::Failed);
            self.sync_kill_switch();
            if self.kill_switch.verified() {
                self.drop_link();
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
            retry_delay(self.failures),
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
        tunnel.set_shape(self.config.shape);
        #[cfg(test)]
        if crate::trace::active() {
            crate::trace::note("start");
            return Ok(());
        }
        // poll() runs on the UI thread; entering the runtime gives from_std/spawn
        // the reactor context they need.
        let _guard = self.rt().enter();
        let (bridge_port, listeners) =
            bridge::bind_listeners(bridge::DEFAULT_BRIDGE_PORT).map_err(TrafficError::Bridge)?;
        let ports = Arc::new(PortMap::for_port(bridge_port));
        let (dns_tx, dns_rx) = tokio::sync::mpsc::channel(128);
        let (inject_tx, inject_rx) = tokio::sync::mpsc::channel(128);
        let health = Arc::new(TrafficHealth::new());
        let (url, token) = (&self.config.server_url, &self.config.token);
        let standby = Standby::new(&tunnel, url, token, self.patience).ok();
        let own = OwnLinks {
            tunnel_port: tunnel.local_port(),
            standby: standby.as_ref().map(Standby::link),
        };
        let capture = Capture::start(
            bridge_port,
            own,
            Arc::clone(&ports),
            dns_tx,
            inject_rx,
            Arc::clone(&health),
        )
        .map_err(TrafficError::Capture)?;
        let bridge_tunnel = Arc::clone(&tunnel);
        let shared = bridge::Shared {
            health: Arc::clone(&health),
            cache: Arc::clone(&self.dns_cache),
            inside: Arc::clone(&self.inside),
        };
        let bridge = self.rt().spawn(async move {
            bridge::run(listeners, bridge_tunnel, ports, dns_rx, inject_tx, shared).await;
        });
        self.traffic = Some(Traffic {
            capture,
            bridge,
            health,
            standby,
        });
        Ok(())
    }

    fn stop_traffic(&mut self) {
        if let Some(mut traffic) = self.traffic.take() {
            // Applications learn that their connections are closed only while the
            // capture still turns the closing packets around. Without them a page or
            // download that waits for data would wait until its own timeout.
            traffic.bridge.abort();
            if let Some(runtime) = &self.runtime {
                runtime.block_on(async {
                    let _ = tokio::time::timeout(CLOSING, &mut traffic.bridge).await;
                    tokio::time::sleep(CLOSING / 4).await;
                });
            }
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
            "Tünel anahtarı kabul edilmedi. Ayarlar'dan düzelt."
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
    fn a_lost_token_is_said_and_keeps_the_logon_task() {
        // The protected settings still name the server when config.json is gone.
        let app = App::new(Config {
            token: String::new(),
            ..complete_config()
        });
        assert!(app.wants_autostart());
        assert_eq!(app.detail_line(), crate::text::ERROR_CONFIG);
        assert!(!App::new(Config::default()).wants_autostart());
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
    fn retry_is_due_only_for_failed_wanted_complete_requests_after_the_delay() {
        use ConnectionState::{Connected, Connecting, Disconnected, Error};
        let now = Instant::now();
        let delay = retry_delay(2);
        let old = Some(now - delay - Duration::from_millis(1));
        let fresh = Some(now - Duration::from_secs(1));
        assert!(retry_due(now, old, Error, true, true, delay));
        assert!(!retry_due(now, fresh, Error, true, true, delay));
        for state in [Connected, Connecting, Disconnected] {
            assert!(!retry_due(now, old, state, true, true, delay));
        }
        assert!(!retry_due(now, old, Error, false, true, delay));
        assert!(!retry_due(now, old, Error, true, false, delay));
        assert!(!retry_due(now, None, Error, true, true, delay));
        assert_eq!(retry_delay(0), Duration::ZERO);
        assert_eq!(retry_delay(1), Duration::from_secs(1));
        assert_eq!(retry_delay(1000), Duration::from_secs(2));
    }

    /// The tunnel is missing, which is how a lost one looks to `poll`.
    #[test]
    fn a_lost_connection_is_blocked_and_retried_at_once() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        app.connect();
        app.model.apply(Event::Connected);
        app.sync_kill_switch();
        app.connected_at = Some(Instant::now() - STABLE_AFTER);
        crate::trace::take();
        assert!(app.poll());
        assert_eq!(app.state(), ConnectionState::Connecting);
        assert_eq!(crate::trace::take(), ["wanted", "Block", "wanted"]);
        // One that breaks right after it was made waits a little.
        app.model.apply(Event::Connected);
        app.connected_at = Some(Instant::now());
        assert!(app.poll());
        assert_eq!(app.state(), ConnectionState::Error);
    }

    /// A connected application whose capture is only noted down.
    fn connected_app() -> App {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        app.connect();
        app.adopt(Arc::new(crate::tunnel::idle_tunnel(1).0));
        assert_eq!(app.state(), ConnectionState::Connected);
        crate::trace::take();
        app
    }

    /// The window is not repainted while a connection stays up, so the line holds
    /// only what does not change.
    #[test]
    fn the_connected_line_names_the_server_and_the_tls_version_only() {
        assert_eq!(connected_app().detail_line(), "perde.example · TLS 1.3");
    }

    #[test]
    fn a_replacement_blocks_before_the_capture_changes_and_opens_after() {
        let mut app = connected_app();
        app.replace_tunnel(Arc::new(crate::tunnel::idle_tunnel(1).0));
        assert_eq!(app.state(), ConnectionState::Connected);
        assert_eq!(
            crate::trace::take(),
            ["wanted", "Block", "drop", "start", "wanted", "Tunnel"]
        );
        // Replaced soon after it was made: the next one gets more time.
        assert_eq!(app.patience, standby::more_patience(standby::PATIENCE));
        app.connected_at = Some(Instant::now() - STEADY_AFTER);
        app.replace_tunnel(Arc::new(crate::tunnel::idle_tunnel(1).0));
        assert_eq!(app.patience, standby::PATIENCE);
    }

    #[test]
    fn the_capture_stays_while_the_block_is_not_in_place() {
        let mut app = connected_app();
        crate::trace::policy_works(false);
        app.replace_tunnel(Arc::new(crate::tunnel::idle_tunnel(1).0));
        assert_eq!(app.state(), ConnectionState::Error);
        app.failures = 0;
        app.poll();
        assert_eq!(app.state(), ConnectionState::Error);
        assert!(!crate::trace::take().contains(&"drop".to_owned()));
        assert_eq!(app.detail_line(), crate::text::ERROR_POLICY);
        // The same for a tunnel that is simply lost.
        let mut app = connected_app();
        crate::trace::policy_works(false);
        app.connected_at = Some(Instant::now() - STABLE_AFTER);
        app.poll();
        assert!(!crate::trace::take().contains(&"drop".to_owned()));
        crate::trace::policy_works(true);
        app.failures = 0;
        app.poll();
        assert_eq!(app.state(), ConnectionState::Connecting);
        assert_eq!(crate::trace::take(), ["wanted", "Block", "drop"]);
    }

    #[test]
    fn start_brings_up_the_watchdog_and_blocks_before_connecting() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        app.start(true);
        assert_eq!(crate::trace::take(), ["watchdog", "wanted", "Block"]);
    }

    #[test]
    fn start_can_leave_the_client_disconnected() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        app.start(false);
        assert_eq!(app.state(), ConnectionState::Disconnected);
        assert!(!app.wants_connection());
        assert_eq!(crate::trace::take(), ["watchdog", "unwanted", "Open"]);
    }

    fn switch(app: &mut App, starts: bool) -> Switch {
        app.switch_to_update(
            || {
                crate::trace::note("successor");
                starts
            },
            || crate::trace::note("revert"),
        )
    }

    #[test]
    fn handing_over_to_an_update_keeps_the_block_until_the_successor_runs() {
        let mut app = connected_app();
        assert_eq!(switch(&mut app, true), Switch::Done);
        // Blocked before the capture stops; nothing opens; clean only once the
        // successor runs.
        assert_eq!(
            crate::trace::take(),
            ["wanted", "Block", "drop", "successor", "clean"]
        );
    }

    #[test]
    fn a_successor_that_does_not_start_gets_the_block_set_again() {
        let mut app = connected_app();
        assert_eq!(switch(&mut app, false), Switch::Failed);
        assert_eq!(app.state(), ConnectionState::Connecting);
        // The successor may have opened the way, so the block is put in place
        // again, and only after the old program is back at its path.
        assert_eq!(
            crate::trace::take(),
            [
                "wanted",
                "Block",
                "drop",
                "successor",
                "revert",
                "wanted",
                "Block"
            ]
        );
    }

    #[test]
    fn an_update_is_not_handed_over_without_the_block() {
        let mut app = connected_app();
        crate::trace::policy_works(false);
        assert_eq!(switch(&mut app, true), Switch::Postponed);
        let calls = crate::trace::take();
        assert!(calls.contains(&"revert".to_owned()));
        assert!(!calls.contains(&"successor".to_owned()));
        assert!(!calls.contains(&"drop".to_owned()));
        assert_eq!(app.state(), ConnectionState::Error);
    }

    #[test]
    fn a_disconnected_client_hands_over_without_blocking() {
        crate::trace::begin();
        let mut app = App::new(complete_config());
        assert_eq!(switch(&mut app, false), Switch::Failed);
        assert_eq!(
            crate::trace::take(),
            ["successor", "revert", "unwanted", "Open"]
        );
        assert_eq!(app.state(), ConnectionState::Disconnected);
    }

    #[test]
    fn a_rejected_release_is_dropped_even_when_downloaded_again() {
        let app = App::new(complete_config());
        app.update_staged.store(true, Ordering::Release);
        app.reject_update("9.9.9".to_owned());
        assert!(!app.take_update(false));
    }

    #[test]
    fn a_downloaded_update_is_installed_once_and_waits_while_busy() {
        let app = App::new(complete_config());
        assert!(!app.take_update(false));
        app.update_staged.store(true, Ordering::Release);
        assert!(!app.take_update(true));
        assert!(app.take_update(false));
        assert!(!app.take_update(false));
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
        app.start(true);
        assert_eq!(app.state(), ConnectionState::Connecting);
        assert!(!app.kill_switch().applied());
        app.disconnect();
        assert_eq!(app.state(), ConnectionState::Disconnected);
        assert!(!app.kill_switch().applied());
        app.shutdown();
    }
}
