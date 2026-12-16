//! Aave V3 adapter (EVM markets that expose the standard `Pool` interface).
//!
//! No Aave address is built in: `AAVE_V3_POOL_<chain id>` must be set from Aave's official address book.

use crate::{
    auth::AuthUser,
    chain::{rpc, ChainClient},
    error::{AppError, AppResult},
    state::AppState,
    units::{parse_u256, units_to_decimal},
};
use alloy::{
    primitives::{Address, Bytes, U256},
    sol,
    sol_types::SolCall,
};
use axum::{
    extract::{Query, State},
    routing::{get, post},
    Json, Router,
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[allow(non_snake_case, clippy::too_many_arguments)]
pub mod abi {
    use super::sol;
    sol! {
        #[sol(rpc)]
        interface IAavePool {
            function borrow(address asset,uint256 amount,uint256 interestRateMode,uint16 referralCode,address onBehalfOf) external;
            function getUserEMode(address user) external view returns(uint256);
            function supply(address asset, uint256 amount, address onBehalfOf, uint16 referralCode) external;
            function withdraw(address asset, uint256 amount, address to) external returns (uint256);
            function repay(address asset, uint256 amount, uint256 interestRateMode, address onBehalfOf) external returns (uint256);
            function getUserAccountData(address user) external view returns (
                uint256 totalCollateralBase, uint256 totalDebtBase, uint256 availableBorrowsBase,
                uint256 currentLiquidationThreshold, uint256 ltv, uint256 healthFactor);
            function getReservesList() external view returns (address[] memory);
            function ADDRESSES_PROVIDER() external view returns (address);
        }
        #[sol(rpc)]
        interface IAaveAddressesProvider {
            function getPool() external view returns(address);
            function getPoolDataProvider() external view returns(address);
            function getPriceOracle() external view returns (address);
        }
        #[sol(rpc)]
        interface IAaveOracle {
            function getAssetPrice(address asset) external view returns(uint256);
            function BASE_CURRENCY() external view returns (address);
            function BASE_CURRENCY_UNIT() external view returns (uint256);
        }
        #[sol(rpc)]
        interface IData {
            function getReserveTokensAddresses(address asset) external view returns(address a,address stable,address variableDebt);
            function getIncentivesController() external view returns(address);
            function getAllUserRewards(address[] assets,address user) external view returns(address[] tokens,uint256[] amounts);
        }
        interface IErc20Approve {
            function approve(address spender, uint256 amount) external returns (bool);
        }
    }
}
use abi::{IAaveAddressesProvider, IAaveOracle, IAavePool, IErc20Approve};

/// Aave "variable" interest rate mode. (Stable rate borrowing is deprecated on V3 and not offered.)
const VARIABLE_RATE: u64 = 2;
/// Aave base-currency unit for USD-denominated markets: 1e8.
const USD_BASE_UNIT: u64 = 100_000_000;

// ------------------------------------------------------------------------------------------
// Pure builders (no I/O): exhaustively unit-tested
// ------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub label: String,
    pub to: Address,
    pub data: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Borrow,
    Supply,
    Withdraw,
    Repay,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Borrow => "borrow",
            Action::Supply => "supply",
            Action::Withdraw => "withdraw",
            Action::Repay => "repay",
        }
    }
}

fn approve_step(token: Address, symbol: &str, spender: Address, amount: U256) -> Step {
    // Always the exact amount: ASAM's transaction risk engine blocks unlimited approvals.
    let data = IErc20Approve::approveCall { spender, amount }.abi_encode();
    Step { label: format!("Approve {symbol} for Aave (exact amount)"), to: token, data: data.into() }
}

#[allow(clippy::too_many_arguments)]
pub fn plan(
    action: Action,
    pool: Address,
    asset: Address,
    symbol: &str,
    amount: U256,
    withdraw_all: bool,
    user: Address,
    allowance: U256,
) -> Result<Vec<Step>, &'static str> {
    if amount.is_zero() {
        return Err("amount must be greater than zero");
    }
    if amount == U256::MAX {
        return Err("use withdraw_all instead of a maximum amount");
    }
    if withdraw_all && action != Action::Withdraw {
        return Err("withdraw_all only applies to withdrawals");
    }
    let mut steps = vec![];
    match action {
        Action::Borrow => {
            let data =
                IAavePool::borrowCall { asset, amount, interestRateMode: U256::from(VARIABLE_RATE), referralCode: 0, onBehalfOf: user }
                    .abi_encode();
            steps.push(Step { label: format!("Borrow {symbol} at variable rate"), to: pool, data: data.into() });
        }
        Action::Supply => {
            if allowance < amount {
                steps.push(approve_step(asset, symbol, pool, amount));
            }
            let data = IAavePool::supplyCall { asset, amount, onBehalfOf: user, referralCode: 0 }.abi_encode();
            steps.push(Step { label: format!("Supply {symbol} to Aave V3"), to: pool, data: data.into() });
        }
        Action::Withdraw => {
            // Aave interprets uint256.max as "withdraw the whole balance"; it is calldata, not an approval.
            let a = if withdraw_all { U256::MAX } else { amount };
            let data = IAavePool::withdrawCall { asset, amount: a, to: user }.abi_encode();
            steps.push(Step { label: format!("Withdraw {symbol} from Aave V3"), to: pool, data: data.into() });
        }
        Action::Repay => {
            if allowance < amount {
                steps.push(approve_step(asset, symbol, pool, amount));
            }
            let data = IAavePool::repayCall { asset, amount, interestRateMode: U256::from(VARIABLE_RATE), onBehalfOf: user }.abi_encode();
            steps.push(Step { label: format!("Repay {symbol} debt on Aave V3"), to: pool, data: data.into() });
        }
    }
    Ok(steps)
}

#[derive(Debug, Clone, PartialEq, Serialize, utoipa::ToSchema)]
pub struct AccountSummary {
    pub total_collateral_usd: Decimal,
    pub total_debt_usd: Decimal,
    pub available_borrows_usd: Decimal,
    /// Weighted liquidation threshold in percent (e.g. 82.5).
    pub liquidation_threshold_pct: Decimal,
    /// Weighted loan-to-value in percent.
    pub ltv_pct: Decimal,
    /// None when the account has no debt (Aave reports uint256.max).
    pub health_factor: Option<Decimal>,
}

/// Converts raw `getUserAccountData` values (USD base, 8 decimals; thresholds in bps; HF 18 decimals).
pub fn summarize(
    collateral: U256,
    debt: U256,
    available: U256,
    liq_threshold_bps: U256,
    ltv_bps: U256,
    hf: U256,
) -> Option<AccountSummary> {
    Some(AccountSummary {
        total_collateral_usd: units_to_decimal(collateral, 8)?,
        total_debt_usd: units_to_decimal(debt, 8)?,
        available_borrows_usd: units_to_decimal(available, 8)?,
        liquidation_threshold_pct: units_to_decimal(liq_threshold_bps, 2)?,
        ltv_pct: units_to_decimal(ltv_bps, 2)?,
        health_factor: if hf == U256::MAX { None } else { Some(units_to_decimal(hf, 18)?) },
    })
}

// ------------------------------------------------------------------------------------------
// On-chain reads
// ------------------------------------------------------------------------------------------

fn pool_for(st: &AppState, chain_id: u64) -> AppResult<Address> {
    st.cfg
        .aave_v3_pools
        .get(&chain_id)
        .copied()
        .ok_or_else(|| AppError::bad_request("Aave V3 is not configured for this network (set AAVE_V3_POOL_<chain id>)"))
}

/// Confirms the configured pool is a self-consistent Aave V3 market whose oracle prices in USD with
/// 8 decimals. This does NOT prove the address is the official one (the operator must copy it from
/// Aave's address book); it prevents mis-reading an ETH-denominated market as USD.
pub async fn verify_usd_market(chain: &ChainClient, pool: Address) -> AppResult<()> {
    let provider_addr = rpc("aave.ADDRESSES_PROVIDER", IAavePool::new(pool, chain.provider()).ADDRESSES_PROVIDER().call()).await?;
    if rpc("getPool", IAaveAddressesProvider::new(provider_addr, chain.provider()).getPool().call()).await? != pool {
        return Err(AppError::bad_request("pool/provider mismatch"));
    }
    let oracle = rpc("aave.getPriceOracle", IAaveAddressesProvider::new(provider_addr, chain.provider()).getPriceOracle().call()).await?;
    let o = IAaveOracle::new(oracle, chain.provider());
    let base = rpc("aave.BASE_CURRENCY", o.BASE_CURRENCY().call()).await?;
    let unit = rpc("aave.BASE_CURRENCY_UNIT", o.BASE_CURRENCY_UNIT().call()).await?;
    if base != Address::ZERO || unit != U256::from(USD_BASE_UNIT) {
        return Err(AppError::bad_request("unsupported Aave market: its base currency is not USD with 8 decimals"));
    }
    Ok(())
}

async fn reserves(chain: &ChainClient, pool: Address) -> AppResult<Vec<Address>> {
    rpc("aave.getReservesList", IAavePool::new(pool, chain.provider()).getReservesList().call()).await
}

pub async fn account_summary(chain: &ChainClient, pool: Address, user: Address) -> AppResult<AccountSummary> {
    verify_usd_market(chain, pool).await?;
    let r = rpc("aave.getUserAccountData", IAavePool::new(pool, chain.provider()).getUserAccountData(user).call()).await?;
    summarize(r.totalCollateralBase, r.totalDebtBase, r.availableBorrowsBase, r.currentLiquidationThreshold, r.ltv, r.healthFactor)
        .ok_or_else(|| AppError::upstream("Aave returned values outside the supported range"))
}

// ------------------------------------------------------------------------------------------
// HTTP
// ------------------------------------------------------------------------------------------

pub fn router() -> Router<AppState> {
    Router::new().route("/position", get(position)).route("/plan", post(plan_handler))
}

#[derive(Debug, Deserialize)]
pub struct PositionQuery {
    chain_id: u64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PositionResponse {
    pub protocol: &'static str,
    pub chain_id: u64,
    pub pool: String,
    pub summary: AccountSummary,
    pub reserves: Vec<Reserve>,
    pub rewards: Vec<Reward>,
}

#[utoipa::path(get, path = "/api/protocols/aave/position", responses((status = 200, body = PositionResponse)))]
pub async fn position(State(st): State<AppState>, user: AuthUser, Query(q): Query<PositionQuery>) -> AppResult<Json<PositionResponse>> {
    let chain = st.chains.get(q.chain_id)?;
    let pool = pool_for(&st, q.chain_id)?;
    let summary = account_summary(chain, pool, user.address()).await?;
    let (reserves, rewards) = balances(chain, pool, user.address()).await?;
    Ok(Json(PositionResponse { protocol: "aave-v3", chain_id: q.chain_id, pool: format!("{pool:#x}"), summary, reserves, rewards }))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct PlanRequest {
    pub chain_id: u64,
    pub action: Action,
    /// Underlying token address (must be a reserve of the configured Aave market).
    pub asset: String,
    /// Amount in the token's base units, base-10 string.
    pub amount: String,
    #[serde(default)]
    pub withdraw_all: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PlanStep {
    pub label: String,
    pub chain_id: u64,
    pub to: String,
    pub data: String,
    pub value_wei: &'static str,
    /// Later steps can only be simulated after earlier ones are confirmed on-chain (e.g. approve → supply).
    pub requires_previous_confirmed: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PlanResponse {
    pub protocol: &'static str,
    pub action: &'static str,
    pub chain_id: u64,
    pub asset: String,
    pub symbol: String,
    pub amount: String,
    pub steps: Vec<PlanStep>,
    pub notes: Vec<String>,
}

/// Builds UNSIGNED calldata. Nothing here is simulated or sent: each step must be passed to
/// `/api/transactions/prepare`, which simulates it, applies risk checks and binds it for signing.
#[utoipa::path(post, path = "/api/protocols/aave/plan", request_body = PlanRequest, responses((status = 200, body = PlanResponse)))]
pub async fn plan_handler(State(st): State<AppState>, user: AuthUser, Json(req): Json<PlanRequest>) -> AppResult<Json<PlanResponse>> {
    let chain = st.chains.get(req.chain_id)?;
    let pool = pool_for(&st, req.chain_id)?;
    let asset = Address::from_str(&req.asset).map_err(|_| AppError::bad_request("invalid asset address"))?;
    let amount = parse_u256(&req.amount).map_err(|e| AppError::bad_request(format!("amount {e}")))?;
    let from = user.address();

    verify_usd_market(chain, pool).await?;
    if !reserves(chain, pool).await?.contains(&asset) {
        return Err(AppError::bad_request("this asset is not a reserve on the configured Aave market"));
    }
    let meta = chain.erc20_meta(asset).await?;
    if matches!(req.action, Action::Supply | Action::Repay) && chain.erc20_balance(asset, from).await? < amount {
        return Err(AppError::bad_request(format!("insufficient {} balance for this amount", meta.symbol)));
    }
    let allowance =
        if matches!(req.action, Action::Withdraw | Action::Borrow) { U256::ZERO } else { chain.erc20_allowance(asset, from, pool).await? };
    let steps = plan(req.action, pool, asset, &meta.symbol, amount, req.withdraw_all, from, allowance).map_err(AppError::bad_request)?;

    st.audit(
        Some(user.id),
        "protocol.plan",
        serde_json::json!({ "protocol": "aave-v3", "action": req.action.as_str(), "chain_id": req.chain_id, "asset": format!("{asset:#x}"), "amount": amount.to_string() }),
    )
    .await?;

    let projection = if req.action == Action::Borrow {
        let hf = guard_borrow(st.cfg.aave_v3_pools.get(&req.chain_id).copied(), chain, pool, from, &steps[0].data).await?;
        if !chain.simulate(from, pool, U256::ZERO, steps[0].data.clone()).await?.success {
            return Err(AppError::bad_request("borrow simulation failed"));
        }
        hf
    } else {
        None
    };
    for step in &steps {
        crate::transactions::register(
            &st,
            user.id,
            req.chain_id,
            step.to,
            &step.data,
            U256::ZERO,
            chrono::Utc::now() + chrono::Duration::minutes(5),
        )
        .await?;
    }
    let multi = steps.len() > 1;
    let mut notes =
        vec!["Nothing has been sent. Each step is prepared, simulated and shown to you before your wallet is asked to sign.".to_string()];
    if let Some(hf) = projection {
        notes.push(format!("Projected health factor {hf} (minimum 1.50). Rates and prices can change."));
    }
    if multi {
        notes.push("The approval must confirm on-chain before the next step can be simulated.".into());
    }
    if req.action == Action::Withdraw {
        notes.push("Withdrawing collateral can lower your health factor; check it on the position page first.".into());
    }
    Ok(Json(PlanResponse {
        protocol: "aave-v3",
        action: req.action.as_str(),
        chain_id: req.chain_id,
        asset: format!("{asset:#x}"),
        symbol: meta.symbol,
        amount: amount.to_string(),
        steps: steps
            .into_iter()
            .enumerate()
            .map(|(i, s)| PlanStep {
                label: s.label,
                chain_id: req.chain_id,
                to: format!("{:#x}", s.to),
                data: format!("0x{}", hex::encode(&s.data)),
                value_wei: "0",
                requires_previous_confirmed: i > 0,
            })
            .collect(),
        notes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transactions::approval_amount;
    use alloy::primitives::{address, keccak256};
    use rust_decimal_macros::dec;

    const POOL: Address = address!("00000000000000000000000000000000000000a1");
    const ASSET: Address = address!("00000000000000000000000000000000000000b2");
    const USER: Address = address!("00000000000000000000000000000000000000c3");

    fn p(action: Action, amount: u64, all: bool, allowance: u64) -> Result<Vec<Step>, &'static str> {
        plan(action, POOL, ASSET, "USDC", U256::from(amount), all, USER, U256::from(allowance))
    }

    #[test]
    fn selectors_match_the_canonical_signatures() {
        assert_eq!(IAavePool::supplyCall::SELECTOR, keccak256("supply(address,uint256,address,uint16)")[..4]);
        assert_eq!(IAavePool::withdrawCall::SELECTOR, keccak256("withdraw(address,uint256,address)")[..4]);
        assert_eq!(IAavePool::repayCall::SELECTOR, keccak256("repay(address,uint256,uint256,address)")[..4]);
        assert_eq!(IErc20Approve::approveCall::SELECTOR, [0x09, 0x5e, 0xa7, 0xb3]);
    }

    #[test]
    fn supply_with_sufficient_allowance_is_one_step_to_the_pool() {
        let s = p(Action::Supply, 1_000, false, 1_000).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].to, POOL);
        let d = &s[0].data;
        assert_eq!(d.len(), 4 + 32 * 4);
        assert_eq!(&d[16..36], ASSET.as_slice(), "asset word");
        assert_eq!(U256::from_be_slice(&d[36..68]), U256::from(1_000u64), "amount word");
        assert_eq!(&d[80..100], USER.as_slice(), "onBehalfOf is the signer, never another address");
    }

    #[test]
    fn supply_with_low_allowance_prepends_an_exact_amount_approval_for_the_pool() {
        let s = p(Action::Supply, 1_000, false, 10).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].to, ASSET);
        assert_eq!(approval_amount(&s[0].data), Some(U256::from(1_000u64)), "exact amount, not unlimited");
        assert_eq!(&s[0].data[16..36], POOL.as_slice(), "spender is the configured pool");
        assert_eq!(s[1].to, POOL);
    }

    #[test]
    fn withdraw_needs_no_approval_and_sends_funds_to_the_user() {
        let s = p(Action::Withdraw, 5, false, 0).unwrap();
        assert_eq!(s.len(), 1);
        assert_eq!(&s[0].data[80..100], USER.as_slice(), "`to` is the signer");
    }

    #[test]
    fn withdraw_all_uses_max_in_calldata_but_is_not_an_approval() {
        let s = p(Action::Withdraw, 5, true, 0).unwrap();
        assert_eq!(U256::from_be_slice(&s[0].data[36..68]), U256::MAX);
        assert_eq!(approval_amount(&s[0].data), None);
    }

    #[test]
    fn repay_uses_variable_rate_and_exact_approval() {
        let s = p(Action::Repay, 500, false, 0).unwrap();
        assert_eq!(s.len(), 2);
        assert_eq!(approval_amount(&s[0].data), Some(U256::from(500u64)));
        assert_eq!(U256::from_be_slice(&s[1].data[68..100]), U256::from(VARIABLE_RATE));
    }

    #[test]
    fn invalid_requests_are_refused() {
        assert!(p(Action::Supply, 0, false, 0).is_err());
        assert!(plan(Action::Supply, POOL, ASSET, "X", U256::MAX, false, USER, U256::ZERO).is_err(), "no max amounts");
        assert!(p(Action::Supply, 5, true, 0).is_err(), "withdraw_all only for withdraw");
        assert!(p(Action::Repay, 5, true, 0).is_err());
    }

    #[test]
    fn account_data_conversion_is_exact() {
        let s = summarize(
            U256::from(1_234_567_000_000u64), // $12,345.67
            U256::from(500_000_000u64),       // $5.00
            U256::from(900_000_000u64),
            U256::from(8250u32),
            U256::from(8000u32),
            U256::from(1_500_000_000_000_000_000u64),
        )
        .unwrap();
        assert_eq!(s.total_collateral_usd, dec!(12345.67));
        assert_eq!(s.total_debt_usd, dec!(5));
        assert_eq!(s.liquidation_threshold_pct, dec!(82.5));
        assert_eq!(s.ltv_pct, dec!(80));
        assert_eq!(s.health_factor, Some(dec!(1.5)));
    }

    #[test]
    fn no_debt_means_no_health_factor_not_a_huge_number() {
        let s = summarize(U256::ZERO, U256::ZERO, U256::ZERO, U256::ZERO, U256::ZERO, U256::MAX).unwrap();
        assert_eq!(s.health_factor, None);
    }

    #[test]
    fn absurd_values_are_rejected_not_wrapped() {
        assert!(summarize(U256::MAX, U256::ZERO, U256::ZERO, U256::ZERO, U256::ZERO, U256::MAX).is_none());
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Reserve {
    asset: String,
    symbol: String,
    decimals: u8,
    supplied: String,
    borrowed: String,
}
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Reward {
    token: String,
    raw: String,
}

async fn balances(c: &ChainClient, pool: Address, user: Address) -> AppResult<(Vec<Reserve>, Vec<Reward>)> {
    use abi::IData;
    let p = c.provider();
    let provider = rpc("provider", IAavePool::new(pool, p).ADDRESSES_PROVIDER().call()).await?;
    let data = rpc("data", IAaveAddressesProvider::new(provider, p).getPoolDataProvider().call()).await?;
    let mut assets = Vec::new();
    let mut groups = std::collections::BTreeMap::<Address, Vec<Address>>::new();
    use futures_util::{stream, StreamExt, TryStreamExt};
    let results = stream::iter(reserves(c, pool).await?)
        .map(|asset| async move {
            let mut positions = vec![];
            let mut controllers = vec![];
            let a = rpc("reserve", IData::new(data, p).getReserveTokensAddresses(asset).call()).await?;
            let (s, v) = tokio::try_join!(c.erc20_balance(a.a, user), c.erc20_balance(a.variableDebt, user))?;
            let d = if a.stable.is_zero() { U256::ZERO } else { c.erc20_balance(a.stable, user).await? };
            let debt = d.checked_add(v).ok_or_else(|| AppError::upstream("debt overflow"))?;
            if !s.is_zero() || !debt.is_zero() {
                let meta = c.erc20_meta(asset).await?;
                positions.push(Reserve {
                    asset: format!("{asset:#x}"),
                    symbol: meta.symbol,
                    decimals: meta.decimals,
                    supplied: s.to_string(),
                    borrowed: debt.to_string(),
                });
            }
            for t in [a.a, a.variableDebt, a.stable].into_iter().filter(|t| !t.is_zero()) {
                let controller = rpc("incentives", IData::new(t, p).getIncentivesController().call()).await?;
                if !controller.is_zero() {
                    controllers.push((controller, t));
                }
            }
            Ok::<_, AppError>((positions, controllers))
        })
        .buffered(4)
        .try_collect::<Vec<_>>()
        .await?;
    for (positions, controllers) in results {
        assets.extend(positions);
        for (controller, t) in controllers {
            groups.entry(controller).or_default().push(t);
        }
    }
    let mut rewards = vec![];
    for (controller, tokens) in groups {
        let r = rpc("rewards", IData::new(controller, p).getAllUserRewards(tokens, user).call()).await?;
        if r.tokens.len() != r.amounts.len() {
            return Err(AppError::upstream("inconsistent rewards"));
        }
        for (t, v) in r.tokens.into_iter().zip(r.amounts) {
            if !v.is_zero() {
                rewards.push(Reward { token: format!("{t:#x}"), raw: v.to_string() });
            }
        }
    }
    Ok((assets, rewards))
}

fn projected(collateral: U256, threshold: U256, debt: U256, extra: U256) -> Option<Decimal> {
    let adjusted = collateral.checked_mul(threshold)?.checked_div(U256::from(10000))?;
    let hf = adjusted.checked_mul(U256::from(1_000_000_000_000_000_000u64))?.checked_div(debt.checked_add(extra)?)?;
    units_to_decimal(hf, 18).filter(|x| *x >= Decimal::new(150, 2))
}

pub async fn guard_borrow(config: Option<Address>, c: &ChainClient, to: Address, user: Address, data: &[u8]) -> AppResult<Option<Decimal>> {
    if !data.starts_with(&IAavePool::borrowCall::SELECTOR) {
        return Ok(None);
    }
    let b = IAavePool::borrowCall::abi_decode_validate(data).map_err(|_| AppError::bad_request("invalid borrow"))?;
    if config != Some(to) || b.onBehalfOf != user || b.interestRateMode != U256::from(2) || b.amount.is_zero() || b.abi_encode() != data {
        return Err(AppError::forbidden("unsupported borrow"));
    }
    verify_usd_market(c, to).await?;
    let pool = IAavePool::new(to, c.provider());
    if !reserves(c, to).await?.contains(&b.asset) || !rpc("emode", pool.getUserEMode(user).call()).await?.is_zero() {
        return Err(AppError::bad_request("unsupported reserve or eMode"));
    }
    let provider = rpc("provider", pool.ADDRESSES_PROVIDER().call()).await?;
    let oracle = rpc("oracle", IAaveAddressesProvider::new(provider, c.provider()).getPriceOracle().call()).await?;
    let price = rpc("price", IAaveOracle::new(oracle, c.provider()).getAssetPrice(b.asset).call()).await?;
    let scale = U256::from(10)
        .checked_pow(U256::from(c.erc20_meta(b.asset).await?.decimals))
        .ok_or_else(|| AppError::bad_request("invalid decimals"))?;
    let extra = b.amount.checked_mul(price).map(|x| x.div_ceil(scale)).ok_or_else(|| AppError::bad_request("borrow value overflow"))?;
    let a = rpc("account", pool.getUserAccountData(user).call()).await?;
    if extra.is_zero() || extra > a.availableBorrowsBase {
        return Err(AppError::forbidden("missing price or insufficient capacity"));
    }
    projected(a.totalCollateralBase, a.currentLiquidationThreshold, a.totalDebtBase, extra)
        .map(Some)
        .ok_or_else(|| AppError::forbidden("projected health factor must be at least 1.50"))
}
#[test]
fn health_floor() {
    let h = |extra: u64| projected(U256::from(200), U256::from(7500), U256::from(50), U256::from(extra));
    assert_eq!(h(50), Some(Decimal::new(150, 2)));
    assert_eq!(h(51), None);
}
