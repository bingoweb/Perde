//! Application state: config, connection model and tunnel lifecycle.

use crate::config::Config;
use crate::model::{ConnectionState, Event, Model};
use crate::tunnel::Tunnel;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Result sent from the background connection task to the UI thread.
pub enum AppEvent {
    Connected(Arc<Tunnel>),
    Failed,
}

/// UI-independent application state.
pub struct App {
    config: Config,
    model: Model,
    tunnel: Option<Arc<Tunnel>>,
    runtime: tokio::runtime::Runtime,
    tx: Sender<AppEvent>,
    rx: Receiver<AppEvent>,
}

impl App {
    /// Build the app state with the given configuration.
    pub fn new(config: Config) -> Self {
        let (tx, rx) = channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        Self {
            config,
            model: Model::new(),
            tunnel: None,
            runtime,
            tx,
            rx,
        }
    }

    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Replace the stored configuration (after the settings form was saved).
    pub fn update_config(&mut self, config: Config) {
        self.config = config;
    }

    #[must_use]
    pub fn state(&self) -> ConnectionState {
        self.model.state()
    }

    #[must_use]
    pub fn tunnel(&self) -> Option<Arc<Tunnel>> {
        self.tunnel.clone()
    }

    /// Start connecting with the saved configuration; ignored while busy.
    pub fn connect(&mut self) {
        if self.model.state().is_busy() {
            return;
        }
        if self.config.server_url.is_empty() || self.config.token.is_empty() {
            self.model.apply(Event::ConnectRequested);
            self.model.apply(Event::Failed);
            return;
        }
        self.model.apply(Event::ConnectRequested);
        let tx = self.tx.clone();
        let url = self.config.server_url.clone();
        let token = self.config.token.clone();
        self.runtime.spawn(async move {
            match Tunnel::connect(&url, &token).await {
                Ok(tunnel) => {
                    let _ = tx.send(AppEvent::Connected(Arc::new(tunnel)));
                }
                Err(_) => {
                    let _ = tx.send(AppEvent::Failed);
                }
            }
        });
    }

    /// Close the tunnel and return to the disconnected state.
    pub fn disconnect(&mut self) {
        if let Some(tunnel) = self.tunnel.take() {
            tunnel.close();
        }
        self.model.apply(Event::DisconnectRequested);
    }

    /// Primary button: connect when idle, disconnect when connected.
    pub fn toggle(&mut self) {
        if self.tunnel.is_some() {
            self.disconnect();
        } else {
            self.connect();
        }
    }

    /// Drain background results; returns true when the visible state changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                AppEvent::Connected(tunnel) => {
                    if self.model.state() == ConnectionState::Connecting {
                        self.tunnel = Some(tunnel);
                        self.model.apply(Event::Connected);
                        changed = true;
                    } else {
                        tunnel.close();
                    }
                }
                AppEvent::Failed => {
                    if self.model.state() == ConnectionState::Connecting {
                        self.model.apply(Event::Failed);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// Close the tunnel on exit.
    pub fn shutdown(&mut self) {
        if let Some(tunnel) = self.tunnel.take() {
            tunnel.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_fails_without_network() {
        let mut app = App::new(Config::default());
        app.connect();
        assert_eq!(app.state(), ConnectionState::Error);
        assert!(app.tunnel().is_none());
        assert!(!app.poll());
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
        let config = Config {
            server_url: "wss://perde.example/tunnel".to_owned(),
            token: "tok".to_owned(),
        };
        app.update_config(config.clone());
        assert_eq!(app.config(), &config);
    }
}
