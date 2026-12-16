//! Wallet portfolio: native + user-tracked ERC-20 balances read directly from the chain,
//! valued with DefiLlama prices only where a price exists (unknown price ≠ zero).

use crate::{
    auth::AuthUser,
    chain::ChainClient,
    error::{AppError, AppResult},
    networks::NetworkKind,
    state::AppState,
    units::units_to_decimal,
};
use alloy::primitives::Address;
use axum::{
    extract::{Path, Query, State},
    routing::{delete, get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Holding {
    pub symbol: String,
    /// None for the native asset.
    pub token_address: Option<String>,
    pub decimals: u8,
    /// Exact balance in base units (decimal string).
    pub raw_balance: String,
    pub balance: Option<Decimal>,
    pub price_usd: Option<Decimal>,
    pub value_usd: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Portfolio {
    pub explanation: crate::explanations::PortfolioExplanation,
    pub chain_id: u64,
    pub network: &'static str,
    pub environment: NetworkKind,
    pub address: String,
    pub holdings: Vec<Holding>,
    /// Sum of USD values. None unless EVERY holding could be priced.
    pub total_usd: Option<Decimal>,
    pub unpriced_assets: Vec<String>,
    /// Age in seconds of the oldest price used.
    pub oldest_price_age_secs: Option<i64>,
    pub as_of: DateTime<Utc>,
}

pub async fn fetch(st: &AppState, user: Uuid, address: Address, chain_id: u64) -> AppResult<Portfolio> {
    let chain: &ChainClient = st.chains.get(chain_id)?;
    let info = chain.info;
    let tokens: Vec<(String, String, i16)> =
        sqlx::query_as("SELECT address, symbol, decimals FROM tracked_tokens WHERE user_id=$1 AND chain_id=$2 ORDER BY symbol")
            .bind(user)
            .bind(chain_id as i64)
            .fetch_all(&st.db)
            .await?;

    let mut holdings = Vec::with_capacity(tokens.len() + 1);
    let native = chain.native_balance(address).await?;
    holdings.push(Holding {
        symbol: info.native_symbol.into(),
        token_address: None,
        decimals: 18,
        raw_balance: native.to_string(),
        balance: units_to_decimal(native, 18),
        price_usd: None,
        value_usd: None,
    });
    use futures_util::{stream, StreamExt, TryStreamExt};
    let erc20 = stream::iter(tokens)
        .map(|(addr, symbol, dec)| async move {
            let a = Address::from_str(&addr).map_err(|e| AppError::Internal(e.into()))?;
            let bal = chain.erc20_balance(a, address).await?;
            Ok::<_, AppError>(Holding {
                symbol,
                token_address: Some(addr),
                decimals: dec as u8,
                raw_balance: bal.to_string(),
                balance: units_to_decimal(bal, dec as u8),
                price_usd: None,
                value_usd: None,
            })
        })
        .buffered(4)
        .try_collect::<Vec<_>>()
        .await?;
    holdings.extend(erc20);

    // Prices exist only for mainnets.
    let mut oldest = None;
    if let Some(chain_name) = info.llama_chain.map(str::to_lowercase) {
        let id_of = |h: &Holding| match &h.token_address {
            None => info.native_price_id.map(String::from),
            Some(a) => Some(format!("{chain_name}:{a}")),
        };
        let ids: Vec<String> = holdings.iter().filter_map(id_of).collect();
        let prices = match st.prices.current(&ids).await {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(error=%e, "price lookup failed; portfolio will be unpriced");
                Default::default()
            }
        };
        for h in &mut holdings {
            if let Some(p) = id_of(h).and_then(|id| prices.get(&id)).filter(|p| p.age_secs <= crate::defi::llama::MAX_PRICE_AGE_SECS) {
                h.price_usd = Some(p.usd);
                h.value_usd = h.balance.and_then(|b| b.checked_mul(p.usd)).map(|v| v.round_dp(2));
                oldest = Some(oldest.map_or(p.age_secs, |o: i64| o.max(p.age_secs)));
            }
        }
    }
    let unpriced: Vec<String> = holdings.iter().filter(|h| h.value_usd.is_none()).map(|h| h.symbol.clone()).collect();
    let total_usd =
        if unpriced.is_empty() { holdings.iter().filter_map(|h| h.value_usd).try_fold(Decimal::ZERO, Decimal::checked_add) } else { None };

    Ok(Portfolio {
        explanation: crate::explanations::PortfolioExplanation {
            valuation: vec![total_usd.map_or_else(
                || "Total unavailable while prices are missing".to_string(),
                |v| format!("Tracked wallet holdings total USD {v}"),
            )],
            limitations: vec![format!("{} unpriced holdings. Protocol positions are excluded.", unpriced.len())],
        },
        chain_id,
        network: info.name,
        environment: info.kind,
        address: format!("{address:#x}"),
        holdings,
        total_usd,
        unpriced_assets: unpriced,
        oldest_price_age_secs: oldest,
        as_of: Utc::now(),
    })
}

#[derive(Deserialize)]
pub struct ChainQuery {
    chain_id: u64,
}

#[utoipa::path(get, path = "/api/portfolio", params(("chain_id" = u64, Query)), responses((status = 200, body = Portfolio)))]
pub async fn get_portfolio(State(st): State<AppState>, user: AuthUser, Query(q): Query<ChainQuery>) -> AppResult<Json<Portfolio>> {
    let mut p = refresh(&st, user.id, user.address(), q.chain_id, false).await?;
    p.explanation = crate::explanations::explain(&st.http, p.explanation).await;
    Ok(Json(p))
}
pub async fn refresh(st: &AppState, uid: Uuid, address: Address, chain: u64, force: bool) -> AppResult<Portfolio> {
    let p = fetch(st, uid, address, chain).await?;
    let mut tx = st.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))").bind(format!("{uid}:{chain}")).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO portfolio_snapshots(user_id,chain_id,total_usd,holdings,taken_at) SELECT $1,$2,$3,$4,$5 WHERE NOT EXISTS(SELECT FROM portfolio_snapshots WHERE user_id=$1 AND chain_id=$2 AND (taken_at>=$5 OR (NOT $6 AND taken_at>now()-interval '10 minutes')))")
.bind(uid).bind(chain as i64).bind(p.total_usd).bind(sqlx::types::Json(&p.holdings)).bind(p.as_of).bind(force).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(p)
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct SnapshotPoint {
    pub taken_at: DateTime<Utc>,
    pub total_usd: Option<Decimal>,
}

#[utoipa::path(get, path = "/api/portfolio/history", params(("chain_id" = u64, Query)), responses((status = 200, body = Vec<SnapshotPoint>)))]
pub async fn history(State(st): State<AppState>, user: AuthUser, Query(q): Query<ChainQuery>) -> AppResult<Json<Vec<SnapshotPoint>>> {
    let rows = sqlx::query_as(
        "SELECT taken_at, total_usd FROM portfolio_snapshots WHERE user_id=$1 AND chain_id=$2 ORDER BY taken_at DESC LIMIT 500",
    )
    .bind(user.id)
    .bind(q.chain_id as i64)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct TrackToken {
    chain_id: u64,
    address: String,
}

/// Adds an ERC-20 to the watch list. Symbol/decimals are read from the contract itself.
#[utoipa::path(post, path = "/api/portfolio/tokens", request_body = TrackToken, responses((status = 200)))]
pub async fn track_token(State(st): State<AppState>, user: AuthUser, Json(req): Json<TrackToken>) -> AppResult<Json<serde_json::Value>> {
    let addr = Address::from_str(&req.address).map_err(|_| AppError::bad_request("invalid token address"))?;
    if addr == Address::ZERO {
        return Err(AppError::bad_request("zero address is not a token"));
    }
    let chain = st.chains.get(req.chain_id)?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_tokens WHERE user_id=$1").bind(user.id).fetch_one(&st.db).await?;
    if count >= 50 {
        return Err(AppError::bad_request("token watch list is limited to 50 entries"));
    }
    let meta = chain.erc20_meta(addr).await.map_err(|e| match e {
        AppError::UpstreamUnavailable(_) => AppError::bad_request("address does not look like an ERC-20 token on this network"),
        o => o,
    })?;
    sqlx::query("INSERT INTO tracked_tokens (user_id, chain_id, address, symbol, decimals) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (user_id, chain_id, address) DO UPDATE SET symbol=EXCLUDED.symbol, decimals=EXCLUDED.decimals")
        .bind(user.id).bind(req.chain_id as i64).bind(format!("{addr:#x}")).bind(&meta.symbol).bind(meta.decimals as i16).execute(&st.db).await?;
    Ok(Json(serde_json::json!({ "symbol": meta.symbol, "decimals": meta.decimals, "address": format!("{addr:#x}") })))
}

#[utoipa::path(delete, path = "/api/portfolio/tokens/{chain_id}/{address}", responses((status = 204)))]
pub async fn untrack_token(
    State(st): State<AppState>,
    user: AuthUser,
    Path((chain_id, address)): Path<(u64, String)>,
) -> AppResult<axum::http::StatusCode> {
    let addr = Address::from_str(&address).map_err(|_| AppError::bad_request("invalid token address"))?;
    sqlx::query("DELETE FROM tracked_tokens WHERE user_id=$1 AND chain_id=$2 AND address=$3")
        .bind(user.id)
        .bind(chain_id as i64)
        .bind(format!("{addr:#x}"))
        .execute(&st.db)
        .await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(get_portfolio))
        .route("/history", get(history))
        .route("/tokens", post(track_token))
        .route("/tokens/{chain_id}/{address}", delete(untrack_token))
}
