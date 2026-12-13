//! A local fake Elm-o-Sanat server for development away from the office.
//! Page paths, field names and labels come from `provider_elmosanat::wire`; pages are rendered by
//! `provider_elmosanat::render` in the real server's layout.

pub mod es_replay;
pub mod personas;
pub mod replay;
mod report;
mod sim;

pub use sim::{FaultMode, Faults, SimConfig, sim_router};

/// Serves `router` on `addr` until the process stops.
pub async fn serve(router: axum::Router, addr: std::net::SocketAddr) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router).await
}
