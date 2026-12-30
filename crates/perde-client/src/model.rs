//! Connection state machine and its visual values from docs/DESIGN.md.

use crate::text;

/// Colours are Win32 COLORREF values (0x00BBGGRR).
pub const DOT_DISCONNECTED: u32 = 0x009E_948B;
pub const DOT_CONNECTED: u32 = 0x0099_D334;
pub const DOT_ERROR: u32 = 0x0071_71F8;

/// Tunnel connection state shown in the window and the tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Error,
}

/// Events that move the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    ConnectRequested,
    Connected,
    Failed,
    DisconnectRequested,
}

impl ConnectionState {
    /// Status text under the title.
    #[must_use]
    pub fn status_text(self) -> &'static str {
        match self {
            Self::Disconnected => text::STATUS_DISCONNECTED,
            Self::Connecting => text::STATUS_CONNECTING,
            Self::Connected => text::STATUS_CONNECTED,
            Self::Error => text::STATUS_ERROR,
        }
    }

    /// Colour of the status dot.
    #[must_use]
    pub fn dot_color(self) -> u32 {
        match self {
            Self::Disconnected | Self::Connecting => DOT_DISCONNECTED,
            Self::Connected => DOT_CONNECTED,
            Self::Error => DOT_ERROR,
        }
    }

    /// True while the tunnel is connected.
    #[must_use]
    pub fn is_connected(self) -> bool {
        matches!(self, Self::Connected)
    }

    /// True while the UI should not start a second connection.
    #[must_use]
    pub fn is_busy(self) -> bool {
        matches!(self, Self::Connecting | Self::Connected)
    }

    /// Tray tooltip for this state.
    #[must_use]
    pub fn tooltip(self) -> &'static str {
        if self.is_connected() {
            text::TOOLTIP_CONNECTED
        } else {
            text::TOOLTIP_DISCONNECTED
        }
    }

    /// Primary button label for this state.
    #[must_use]
    pub fn button_label(self) -> &'static str {
        if self.is_connected() {
            text::BUTTON_DISCONNECT
        } else {
            text::BUTTON_CONNECT
        }
    }
}

/// State machine holder.
#[derive(Debug, Default)]
pub struct Model {
    state: ConnectionState,
}

impl Model {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn state(&self) -> ConnectionState {
        self.state
    }

    /// Apply one event.
    pub fn apply(&mut self, event: Event) {
        self.state = match (self.state, event) {
            (ConnectionState::Disconnected | ConnectionState::Error, Event::ConnectRequested) => {
                ConnectionState::Connecting
            }
            (ConnectionState::Connected, Event::ConnectRequested) => ConnectionState::Connected,
            (ConnectionState::Connecting, Event::ConnectRequested) => ConnectionState::Connecting,
            (ConnectionState::Connecting, Event::Connected) => ConnectionState::Connected,
            (ConnectionState::Connecting, Event::Failed) => ConnectionState::Error,
            (ConnectionState::Connected, Event::Failed) => ConnectionState::Error,
            (_, Event::DisconnectRequested) => ConnectionState::Disconnected,
            (state, _) => state,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_disconnected() {
        let model = Model::new();
        assert_eq!(model.state(), ConnectionState::Disconnected);
        assert_eq!(model.state().status_text(), "Bağlı değil");
        assert_eq!(model.state().button_label(), "Bağlan");
        assert_eq!(model.state().tooltip(), "Perde — Bağlı değil");
    }

    #[test]
    fn follows_the_connect_path() {
        let mut model = Model::new();
        model.apply(Event::ConnectRequested);
        assert_eq!(model.state(), ConnectionState::Connecting);
        assert_eq!(model.state().status_text(), "Bağlanıyor…");
        model.apply(Event::Connected);
        assert_eq!(model.state(), ConnectionState::Connected);
        assert_eq!(model.state().status_text(), "Bağlı");
        assert_eq!(model.state().button_label(), "Bağlantıyı kes");
        assert_eq!(model.state().tooltip(), "Perde — Bağlı");
    }

    #[test]
    fn failed_connection_shows_error() {
        let mut model = Model::new();
        model.apply(Event::ConnectRequested);
        model.apply(Event::Failed);
        assert_eq!(model.state(), ConnectionState::Error);
        assert_eq!(model.state().status_text(), "Bağlantı kurulamadı");
        model.apply(Event::ConnectRequested);
        assert_eq!(model.state(), ConnectionState::Connecting);
    }

    #[test]
    fn disconnect_returns_to_start_from_every_state() {
        for state in [
            ConnectionState::Disconnected,
            ConnectionState::Connecting,
            ConnectionState::Connected,
            ConnectionState::Error,
        ] {
            let mut model = Model { state };
            model.apply(Event::DisconnectRequested);
            assert_eq!(model.state(), ConnectionState::Disconnected);
        }
    }

    #[test]
    fn connected_ignores_a_second_connect_and_disconnect_clears_busy() {
        let mut model = Model::new();
        model.apply(Event::ConnectRequested);
        model.apply(Event::Connected);
        assert!(model.state().is_connected());
        model.apply(Event::ConnectRequested);
        assert_eq!(model.state(), ConnectionState::Connected);
        model.apply(Event::DisconnectRequested);
        assert!(!model.state().is_busy());
        assert_eq!(model.state(), ConnectionState::Disconnected);
    }

    #[test]
    fn dot_colours_match_design() {
        assert_eq!(ConnectionState::Disconnected.dot_color(), 0x009E_948B);
        assert_eq!(ConnectionState::Connected.dot_color(), 0x0099_D334);
        assert_eq!(ConnectionState::Error.dot_color(), 0x0071_71F8);
    }
}
