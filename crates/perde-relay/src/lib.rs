//! Perde tunnel relay.

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use std::sync::Arc;

/// Default loopback address the relay listens on behind the Cloudflare tunnel.
pub const DEFAULT_BIND: &str = "127.0.0.1:18100";

/// Shared relay state.
#[derive(Clone)]
pub struct RelayState {
    version: Arc<str>,
}

impl RelayState {
    /// Create the state with the crate version.
    // Router is already marked must_use by axum.
    pub fn new() -> Self {
        Self {
            version: Arc::from(env!("CARGO_PKG_VERSION")),
        }
    }
}

impl Default for RelayState {
    fn default() -> Self {
        Self::new()
    }
}

/// Build the HTTP router.
pub fn router(state: RelayState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .with_state(state)
}

async fn healthz(State(state): State<RelayState>) -> impl IntoResponse {
    let body = serde_json::json!({ "ok": true, "version": state.version.as_ref(), "protocol": perde_core::PROTOCOL_VERSION });
    (StatusCode::OK, body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_reports_package_version() {
        let state = RelayState::new();
        assert_eq!(state.version.as_ref(), env!("CARGO_PKG_VERSION"));
    }
}
