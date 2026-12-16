use crate::{
    chain::ChainRegistry,
    config::Config,
    defi::llama::{PriceClient, YieldsClient},
    error::AppResult,
};
use sqlx::PgPool;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub db: PgPool,
    pub chains: ChainRegistry,
    pub http: reqwest::Client,
    pub yields: YieldsClient,
    pub prices: PriceClient,
}

impl AppState {
    pub fn new(cfg: Config, db: PgPool, chains: ChainRegistry) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(5))
            .user_agent(concat!("asam/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("static reqwest client configuration is valid");
        let yields = YieldsClient::new(http.clone(), cfg.defillama_yields_url.clone());
        let prices = PriceClient::new(http.clone(), cfg.defillama_coins_url.clone());
        Self { cfg: Arc::new(cfg), db, chains, http, yields, prices }
    }

    /// Append-only audit trail.
    pub async fn audit(&self, user: Option<uuid::Uuid>, event: &str, details: serde_json::Value) -> AppResult<()> {
        sqlx::query("INSERT INTO audit_events (user_id, event_type, details) VALUES ($1, $2, $3)")
            .bind(user)
            .bind(event)
            .bind(details)
            .execute(&self.db)
            .await?;
        Ok(())
    }
}
