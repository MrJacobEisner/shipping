use std::net::{Ipv6Addr, SocketAddr};
use std::sync::Arc;

use anyhow::Context;
use shipping::http::{router, AppState};
use shipping::metrics::Metrics;
use shipping::{Config, RabbitPublisher};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

/// lapin logs every failed connection attempt at ERROR; the supervisor already
/// reports those (with retry timing), so lapin is silenced unless RUST_LOG asks.
const DEFAULT_LOG_FILTER: &str = "info,lapin=off";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        .with_target(false)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let cfg = Config::from_env()?;
    info!(
        port = cfg.port,
        rabbitmq = %cfg.rabbit.redacted_uri(),
        version = env!("CARGO_PKG_VERSION"),
        "starting shipping service"
    );

    let publisher = Arc::new(RabbitPublisher::start(cfg.rabbit.clone()));
    let state = AppState {
        publisher: publisher.clone(),
        metrics: Metrics::new(cfg.service_name.clone()),
        service_name: cfg.service_name.clone(),
    };

    // Dual-stack where available, IPv4-only otherwise.
    let listener =
        match TcpListener::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, cfg.port))).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(("0.0.0.0", cfg.port))
                .await
                .with_context(|| format!("binding port {}", cfg.port))?,
        };
    info!(addr = %listener.local_addr()?, "listening");

    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("shutting down");
    publisher.shutdown().await;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
