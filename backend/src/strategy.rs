//! Per-user strategy settings = the limits every recommendation and transaction is checked against.

use crate::{
    auth::AuthUser,
    defi::risk::{Limits, Tolerance},
    error::{AppError, AppResult},
    networks,
    state::AppState,
};
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StrategySettings {
    pub risk_tolerance: Tolerance,
    pub max_tx_value_usd: Decimal,
    pub max_position_usd: Decimal,
    pub max_protocol_exposure_pct: Decimal,
    pub max_chain_exposure_pct: Decimal,
    pub max_slippage_bps: u32,
    pub max_gas_usd: Decimal,
    pub min_tvl_usd: Decimal,
    /// Empty = all enabled networks allowed.
    pub allowed_chains: Vec<u64>,
    /// Empty = all protocols allowed (lower-case DefiLlama project slugs).
    pub allowed_protocols: Vec<String>,
    /// Automation only schedules *analysis*; every transaction still needs your wallet signature.
    pub automation_enabled: bool,
    pub emergency_paused: bool,
}

impl StrategySettings {
    pub fn validate(&self) -> Result<(), String> {
        let money = |n: &str, v: Decimal, max: Decimal| {
            if v < Decimal::ZERO || v > max {
                Err(format!("{n} must be between 0 and {max}"))
            } else {
                Ok(())
            }
        };
        money("max_tx_value_usd", self.max_tx_value_usd, dec!(1_000_000_000))?;
        money("max_position_usd", self.max_position_usd, dec!(1_000_000_000))?;
        money("max_gas_usd", self.max_gas_usd, dec!(100_000))?;
        money("min_tvl_usd", self.min_tvl_usd, dec!(1_000_000_000_000))?;
        for (n, v) in
            [("max_protocol_exposure_pct", self.max_protocol_exposure_pct), ("max_chain_exposure_pct", self.max_chain_exposure_pct)]
        {
            if v <= Decimal::ZERO || v > dec!(100) {
                return Err(format!("{n} must be in (0, 100]"));
            }
        }
        if !(1..=1000).contains(&self.max_slippage_bps) {
            return Err("max_slippage_bps must be 1..=1000".into());
        }
        if let Some(c) = self.allowed_chains.iter().find(|c| networks::by_chain_id(**c).is_none()) {
            return Err(format!("unknown chain id {c}"));
        }
        if self.allowed_chains.len() > 16 || self.allowed_protocols.len() > 100 {
            return Err("too many allowlist entries".into());
        }
        if self
            .allowed_protocols
            .iter()
            .any(|p| p.is_empty() || p.len() > 64 || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
        {
            return Err("protocol slugs must be 1-64 chars of a-z 0-9 - _ .".into());
        }
        Ok(())
    }
    pub fn limits(&self) -> Limits {
        Limits {
            tolerance: self.risk_tolerance,
            max_tx_value_usd: self.max_tx_value_usd,
            max_position_usd: self.max_position_usd,
            max_protocol_exposure_pct: self.max_protocol_exposure_pct,
            max_chain_exposure_pct: self.max_chain_exposure_pct,
            max_slippage_bps: self.max_slippage_bps,
            max_gas_usd: self.max_gas_usd,
            min_tvl_usd: self.min_tvl_usd,
            allowed_chains: self.allowed_chains.clone(),
            allowed_protocols: self.allowed_protocols.iter().map(|p| p.to_lowercase()).collect(),
            emergency_paused: self.emergency_paused,
        }
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    risk_tolerance: String,
    max_tx_value_usd: Decimal,
    max_position_usd: Decimal,
    max_protocol_exposure_pct: Decimal,
    max_chain_exposure_pct: Decimal,
    max_slippage_bps: i32,
    max_gas_usd: Decimal,
    min_tvl_usd: Decimal,
    allowed_chains: Vec<i64>,
    allowed_protocols: Vec<String>,
    automation_enabled: bool,
    emergency_paused: bool,
}

pub async fn load(st: &AppState, user: Uuid) -> AppResult<StrategySettings> {
    sqlx::query("INSERT INTO strategy_settings (user_id) VALUES ($1) ON CONFLICT DO NOTHING").bind(user).execute(&st.db).await?;
    let r: Row = sqlx::query_as("SELECT risk_tolerance, max_tx_value_usd, max_position_usd, max_protocol_exposure_pct, max_chain_exposure_pct, max_slippage_bps, max_gas_usd, min_tvl_usd, allowed_chains, allowed_protocols, automation_enabled, emergency_paused FROM strategy_settings WHERE user_id = $1")
        .bind(user).fetch_one(&st.db).await?;
    Ok(StrategySettings {
        risk_tolerance: Tolerance::parse(&r.risk_tolerance).unwrap_or(Tolerance::Conservative),
        max_tx_value_usd: r.max_tx_value_usd,
        max_position_usd: r.max_position_usd,
        max_protocol_exposure_pct: r.max_protocol_exposure_pct,
        max_chain_exposure_pct: r.max_chain_exposure_pct,
        max_slippage_bps: r.max_slippage_bps as u32,
        max_gas_usd: r.max_gas_usd,
        min_tvl_usd: r.min_tvl_usd,
        allowed_chains: r.allowed_chains.into_iter().map(|c| c as u64).collect(),
        allowed_protocols: r.allowed_protocols,
        automation_enabled: r.automation_enabled,
        emergency_paused: r.emergency_paused,
    })
}

fn tol_str(t: Tolerance) -> &'static str {
    match t {
        Tolerance::Conservative => "conservative",
        Tolerance::Balanced => "balanced",
        Tolerance::Aggressive => "aggressive",
    }
}

#[utoipa::path(get, path = "/api/strategy", responses((status = 200, body = StrategySettings)))]
pub async fn get_settings(State(st): State<AppState>, user: AuthUser) -> AppResult<Json<StrategySettings>> {
    Ok(Json(load(&st, user.id).await?))
}

#[utoipa::path(put, path = "/api/strategy", request_body = StrategySettings, responses((status = 200, body = StrategySettings)))]
pub async fn put_settings(
    State(st): State<AppState>,
    user: AuthUser,
    Json(mut s): Json<StrategySettings>,
) -> AppResult<Json<StrategySettings>> {
    s.validate().map_err(AppError::bad_request)?;
    s.allowed_protocols = s.allowed_protocols.into_iter().map(|p| p.to_lowercase()).collect();
    let chains: Vec<i64> = s.allowed_chains.iter().map(|c| *c as i64).collect();
    sqlx::query("UPDATE strategy_settings SET risk_tolerance=$2, max_tx_value_usd=$3, max_position_usd=$4, max_protocol_exposure_pct=$5, max_chain_exposure_pct=$6, max_slippage_bps=$7, max_gas_usd=$8, min_tvl_usd=$9, allowed_chains=$10, allowed_protocols=$11, automation_enabled=$12, emergency_paused=$13, updated_at=now() WHERE user_id=$1")
        .bind(user.id).bind(tol_str(s.risk_tolerance)).bind(s.max_tx_value_usd).bind(s.max_position_usd).bind(s.max_protocol_exposure_pct)
        .bind(s.max_chain_exposure_pct).bind(s.max_slippage_bps as i32).bind(s.max_gas_usd).bind(s.min_tvl_usd).bind(&chains)
        .bind(&s.allowed_protocols).bind(s.automation_enabled).bind(s.emergency_paused).execute(&st.db).await?;
    st.audit(Some(user.id), "strategy.update", serde_json::to_value(&s).map_err(|e| AppError::Internal(e.into()))?).await?;
    Ok(Json(s))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct PauseRequest {
    paused: bool,
}

/// Emergency stop: blocks every recommendation/preparation immediately.
#[utoipa::path(post, path = "/api/strategy/pause", request_body = PauseRequest, responses((status = 200, body = StrategySettings)))]
pub async fn pause(State(st): State<AppState>, user: AuthUser, Json(req): Json<PauseRequest>) -> AppResult<Json<StrategySettings>> {
    sqlx::query("UPDATE strategy_settings SET emergency_paused=$2, updated_at=now() WHERE user_id=$1")
        .bind(user.id)
        .bind(req.paused)
        .execute(&st.db)
        .await?;
    st.audit(Some(user.id), if req.paused { "strategy.emergency_pause" } else { "strategy.resume" }, serde_json::json!({})).await?;
    Ok(Json(load(&st, user.id).await?))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/", get(get_settings).put(put_settings)).route("/pause", post(pause))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ok() -> StrategySettings {
        StrategySettings {
            risk_tolerance: Tolerance::Balanced,
            max_tx_value_usd: dec!(100),
            max_position_usd: dec!(1000),
            max_protocol_exposure_pct: dec!(25),
            max_chain_exposure_pct: dec!(50),
            max_slippage_bps: 50,
            max_gas_usd: dec!(10),
            min_tvl_usd: dec!(1000000),
            allowed_chains: vec![1, 8453],
            allowed_protocols: vec!["aave-v3".into()],
            automation_enabled: false,
            emergency_paused: false,
        }
    }
    #[test]
    fn valid_passes() {
        assert!(ok().validate().is_ok());
    }
    #[test]
    fn rejects_bad_values() {
        let mut s = ok();
        s.max_slippage_bps = 0;
        assert!(s.validate().is_err());
        let mut s = ok();
        s.max_protocol_exposure_pct = dec!(101);
        assert!(s.validate().is_err());
        let mut s = ok();
        s.max_tx_value_usd = dec!(-1);
        assert!(s.validate().is_err());
        let mut s = ok();
        s.allowed_chains = vec![999999];
        assert!(s.validate().is_err());
        let mut s = ok();
        s.allowed_protocols = vec!["a b".into()];
        assert!(s.validate().is_err());
        let mut s = ok();
        s.allowed_protocols = vec!["x'; DROP TABLE users;--".into()];
        assert!(s.validate().is_err());
    }
}
