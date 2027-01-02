//! Perde relay binary.

use perde_relay::{AppState, DEFAULT_BIND, RelayConfig, router};
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let config = match RelayConfig::from_env() {
        Ok(config) => config,
        Err(message) => {
            eprintln!("perde-relay: {message}");
            std::process::exit(1);
        }
    };
    let bind = std::env::var("PERDE_BIND").unwrap_or_else(|_| DEFAULT_BIND.to_owned());
    let listener = match tokio::net::TcpListener::bind(&bind).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("perde-relay: cannot bind {bind}: {err}");
            std::process::exit(1);
        }
    };
    let state = AppState::new(config);
    tokio::spawn(Arc::clone(&state.places).keep());
    tokio::spawn(Arc::clone(&state.usage).keep());
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    if let Err(err) = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
    {
        eprintln!("perde-relay: server error: {err}");
        std::process::exit(1);
    }
}
