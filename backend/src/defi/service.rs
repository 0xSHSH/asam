//! Glue between data sources, the user's limits/portfolio and the recommendation pipeline.

use super::{
    exposure,
    llama::{Opportunity, MAX_PRICE_AGE_SECS},
    recommend::{analyze, Analysis},
    risk::ActionContext,
};
use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    networks::NetworkKind,
    portfolio,
    protocols::aave,
    state::AppState,
    strategy,
    units::units_to_decimal,
};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::HashMap;

/// Gas assumed for a typical protocol deposit. Real protocols vary; the transaction
/// simulation at preparation time replaces this estimate with a measured one.
pub const ASSUMED_ENTRY_GAS: u64 = 250_000;

pub struct AnalyzeInput {
    pub amount_usd: Option<Decimal>,
    pub chain_id: Option<u64>,
    pub top_n: usize,
}

pub async fn analyze_for_user(st: &AppState, user: &AuthUser, input: AnalyzeInput) -> AppResult<Analysis> {
    let settings = strategy::load(st, user.id).await?;
    let limits = settings.limits();
    let amount = input.amount_usd.unwrap_or_else(|| settings.max_tx_value_usd.min(settings.max_position_usd));
    if amount <= Decimal::ZERO || amount > dec!(1_000_000_000) {
        return Err(AppError::bad_request("amount_usd must be positive"));
    }

    // Mainnets for which we have an RPC. Testnets have no yield data.
    let chains: Vec<_> = st.chains.all().filter(|c| c.info.kind == NetworkKind::Mainnet && c.info.llama_chain.is_some()).collect();
    if chains.is_empty() {
        return Err(AppError::bad_request("no mainnet network is enabled; yield data exists only for mainnets"));
    }

    let pools = st.yields.pools().await?;
    let enabled: Vec<u64> =
        chains.iter().filter(|c| input.chain_id.is_none_or(|id| id == c.info.chain_id)).map(|c| c.info.chain_id).collect();
    let candidates: Vec<Opportunity> = pools.iter().filter(|p| enabled.contains(&p.chain_id)).cloned().collect();

    // Portfolio = idle wallet balances + the DeFi positions we can read (Aave V3 where configured).
    // Positions in protocols without an adapter are invisible here (documented limitation). If a
    // configured position read FAILS, the total becomes unknown and the risk engine blocks: exposure
    // is never silently understated.
    let mut book = exposure::Book::default();
    let mut gas_usd: HashMap<u64, Decimal> = HashMap::new();
    let mut total = Some(Decimal::ZERO);
    let mut oldest_age: Option<i64> = None;
    for c in &chains {
        let p = portfolio::fetch(st, user.id, user.address(), c.info.chain_id).await?;
        total = match (p.total_usd, total) {
            (Some(t), Some(acc)) => acc.checked_add(t),
            _ => None,
        };
        oldest_age = match (oldest_age, p.oldest_price_age_secs) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        for hld in &p.holdings {
            if let Some(usd) = hld.value_usd.filter(|u| *u > Decimal::ZERO) {
                book.holdings.push(exposure::Holding {
                    protocol: None,
                    chain_id: c.info.chain_id,
                    asset: hld.symbol.clone(),
                    usd,
                    stable: None,
                });
            }
        }
        if let Some(pool) = st.cfg.aave_v3_pools.get(&c.info.chain_id) {
            match aave::account_summary(c, *pool, user.address()).await {
                Ok(a) => {
                    if a.total_collateral_usd > Decimal::ZERO {
                        total = total.and_then(|t| t.checked_add(a.total_collateral_usd));
                        book.holdings.push(exposure::Holding {
                            protocol: Some("aave-v3".into()),
                            chain_id: c.info.chain_id,
                            asset: "supplied".into(),
                            usd: a.total_collateral_usd,
                            stable: None,
                        });
                    }
                }
                Err(e) => {
                    tracing::warn!(chain_id = c.info.chain_id, error = %e, "Aave position read failed; exposure unknown");
                    total = None;
                }
            }
        }
        if let (Some(price), Ok(gp)) = (p.holdings.first().and_then(|h| h.price_usd), c.gas_price_wei().await) {
            if let Some(eth_per_gas) = units_to_decimal(alloy::primitives::U256::from(gp), 18) {
                gas_usd.insert(c.info.chain_id, (eth_per_gas * Decimal::from(ASSUMED_ENTRY_GAS) * price).round_dp(4));
            }
        }
    }
    let ctx = ActionContext {
        amount_usd: amount,
        portfolio_usd: total,
        chain_exposure_usd: Decimal::ZERO,
        protocol_exposures: book.protocol_map(),
        gas_cost_usd: None,
        slippage_bps: None,
        price_age_secs: oldest_age.or(Some(MAX_PRICE_AGE_SECS + 1)).filter(|_| total.is_some()),
    };
    let result = analyze(
        &candidates,
        &limits,
        &ctx,
        &|cid| (book.chain_exposure_before_deploy(cid, amount), gas_usd.get(&cid).copied()),
        input.top_n,
    );
    Ok(result)
}
