//! Perde relay binary.

use perde_relay::{DEFAULT_BIND, RelayState, router};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bind = std::env::var("PERDE_BIND").unwrap_or_else(|_| DEFAULT_BIND.to_owned());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    axum::serve(listener, router(RelayState::new())).await?;
    Ok(())
}
