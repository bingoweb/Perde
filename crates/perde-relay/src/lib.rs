//! Perde tunnel relay.

pub mod auth;
pub mod places;
pub mod relay;
pub mod server;
pub mod usage;

pub use server::{AppState, RelayConfig, router};

/// Default loopback address the relay listens on behind the Cloudflare tunnel.
pub const DEFAULT_BIND: &str = "127.0.0.1:18100";
