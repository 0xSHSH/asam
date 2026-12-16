use anyhow::{Context, Result};
use asam_backend::{
    agents, api,
    chain::ChainRegistry,
    config::{AppEnv, Config},
    state::AppState,
    transactions, MIGRATOR,
};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

#[tokio::main]
async fn main() -> Result<()> {
    let _ = dotenvy::dotenv();
    let cfg = Config::from_env().context("invalid configuration")?;

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tower_http=info,sqlx=warn"));
    if cfg.env == AppEnv::Production {
        tracing_subscriber::registry().with(filter).with(fmt::layer().json()).init();
    } else {
        tracing_subscriber::registry().with(filter).with(fmt::layer()).init();
    }
    tracing::info!(config = ?cfg, "starting ASAM");

    let db = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .connect(&cfg.database_url)
        .await
        .context("could not connect to PostgreSQL")?;
    MIGRATOR.run(&db).await.context("database migration failed")?;

    let chains = ChainRegistry::from_config(&cfg);
    for (id, res) in chains.verify_all().await {
        match res {
            Ok(()) => tracing::info!(chain_id = id, "RPC verified"),
            Err(e) if cfg.env == AppEnv::Production => anyhow::bail!("RPC for chain {id} failed verification: {e}"),
            Err(e) => tracing::warn!(chain_id = id, error = %e, "RPC not reachable or wrong chain id; continuing in non-production mode"),
        }
    }

    let bind = cfg.bind_addr;
    let state = AppState::new(cfg, db, chains);
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let monitor = transactions::spawn_monitor(state.clone(), stop_rx.clone());
    let refresh = tokio::spawn(asam_backend::activity::portfolio_refresh(state.clone(), stop_rx.clone()));
    let automation = agents::spawn_automation(state.clone(), stop_rx);

    let app = api::build_router(state, true);
    let listener = tokio::net::TcpListener::bind(bind).await.with_context(|| format!("cannot bind {bind}"))?;
    tracing::info!(%bind, "listening");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutdown signal received");
        })
        .await?;
    let _ = stop_tx.send(true);
    let _ = tokio::join!(monitor, automation, refresh);
    Ok(())
}
