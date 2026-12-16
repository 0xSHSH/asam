//! Risk engine. Pure, deterministic, decimal-based. Produces a structured assessment
//! BEFORE any recommendation is shown or any transaction is prepared.
//! Blocking conditions can never be bypassed by a high score.

use super::llama::Opportunity;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Tolerance {
    Conservative,
    Balanced,
    Aggressive,
}

impl Tolerance {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "conservative" => Some(Self::Conservative),
            "balanced" => Some(Self::Balanced),
            "aggressive" => Some(Self::Aggressive),
            _ => None,
        }
    }
    pub fn max_level(self) -> RiskLevel {
        match self {
            Self::Conservative => RiskLevel::Low,
            Self::Balanced => RiskLevel::Medium,
            Self::Aggressive => RiskLevel::High,
        }
    }
}

/// User-configured limits (mirrors `strategy_settings`).
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Limits {
    pub tolerance: Tolerance,
    pub max_tx_value_usd: Decimal,
    pub max_position_usd: Decimal,
    pub max_protocol_exposure_pct: Decimal,
    pub max_chain_exposure_pct: Decimal,
    pub max_slippage_bps: u32,
    pub max_gas_usd: Decimal,
    pub min_tvl_usd: Decimal,
    pub allowed_chains: Vec<u64>,
    pub allowed_protocols: Vec<String>,
    pub emergency_paused: bool,
}

/// What we know about the action being assessed.
#[derive(Debug, Clone, Default)]
pub struct ActionContext {
    /// Proposed amount to deploy, in USD.
    pub amount_usd: Decimal,
    /// Total wallet value across tracked assets in USD (None if prices unavailable).
    pub portfolio_usd: Option<Decimal>,
    /// Existing USD value already on the target chain, EXCLUDING the funds about to be deployed
    /// (see `exposure::Book::chain_exposure_before_deploy`).
    pub chain_exposure_usd: Decimal,
    /// Existing USD exposure per protocol (lowercase protocol name) before the action. The assessed
    /// pool's protocol is looked up here so concentration is judged on the post-action portfolio.
    pub protocol_exposures: std::collections::BTreeMap<String, Decimal>,
    /// Estimated gas cost of the action in USD (None if unknown).
    pub gas_cost_usd: Option<Decimal>,
    /// Expected slippage in bps (None if the action has no swap leg).
    pub slippage_bps: Option<u32>,
    /// Oldest price age used, seconds.
    pub price_age_secs: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RiskAssessment {
    pub level: RiskLevel,
    /// 0 (safest) – 100 (riskiest).
    pub score: u32,
    pub warnings: Vec<String>,
    /// Any entry here forbids preparing/executing the action.
    pub blocking: Vec<String>,
    pub recommendations: Vec<String>,
    pub metrics: Vec<RiskMetric>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RiskMetric {
    pub name: String,
    pub value: String,
    pub limit: Option<String>,
}

impl RiskAssessment {
    pub fn is_blocked(&self) -> bool {
        !self.blocking.is_empty()
    }
}

fn metric(name: &str, value: impl ToString, limit: Option<String>) -> RiskMetric {
    RiskMetric { name: name.into(), value: value.to_string(), limit }
}

pub fn assess(opp: &Opportunity, ctx: &ActionContext, lim: &Limits) -> RiskAssessment {
    let mut warnings = vec![];
    let mut blocking = vec![];
    let mut recs = vec![];
    let mut metrics = vec![];
    let mut points: i32 = 0; // risk points, clamped to 0..=100

    // ---- hard limits -------------------------------------------------------------------
    if lim.emergency_paused {
        blocking.push("Emergency pause is active: all actions are blocked.".into());
    }
    if !lim.allowed_chains.is_empty() && !lim.allowed_chains.contains(&opp.chain_id) {
        blocking.push(format!("Chain {} is not in your allowed chains.", opp.chain));
    }
    if !lim.allowed_protocols.is_empty() && !lim.allowed_protocols.iter().any(|p| p.eq_ignore_ascii_case(&opp.protocol)) {
        blocking.push(format!("Protocol '{}' is not in your allowed protocols.", opp.protocol));
    }
    if ctx.amount_usd > lim.max_tx_value_usd {
        blocking.push(format!("Amount ${} exceeds your max transaction value ${}.", ctx.amount_usd.round_dp(2), lim.max_tx_value_usd));
    }
    if ctx.amount_usd > lim.max_position_usd {
        blocking.push(format!("Amount ${} exceeds your max position size ${}.", ctx.amount_usd.round_dp(2), lim.max_position_usd));
    }
    metrics.push(metric("amount_usd", ctx.amount_usd.round_dp(2), Some(lim.max_tx_value_usd.to_string())));

    if opp.tvl_usd < lim.min_tvl_usd {
        blocking.push(format!("Pool TVL ${} is below your minimum ${}.", opp.tvl_usd.round_dp(0), lim.min_tvl_usd));
    }
    metrics.push(metric("tvl_usd", opp.tvl_usd.round_dp(0), Some(lim.min_tvl_usd.to_string())));

    // ---- liquidity / market impact ----------------------------------------------------
    let share = if opp.tvl_usd > Decimal::ZERO { ctx.amount_usd / opp.tvl_usd * dec!(100) } else { dec!(100) };
    metrics.push(metric("pool_share_pct", share.round_dp(4), Some("1".into())));
    if share > dec!(1) {
        blocking.push(format!("Position would be {}% of pool TVL (>1%): too large for the pool's liquidity.", share.round_dp(2)));
    } else if share > dec!(0.1) {
        warnings.push(format!("Position is {}% of pool TVL; exit liquidity may be thin.", share.round_dp(3)));
        points += 8;
    }
    if opp.tvl_usd < dec!(10_000_000) {
        points += 12;
        warnings.push("TVL under $10M: smaller pools are easier to drain or manipulate.".into());
    } else if opp.tvl_usd < dec!(100_000_000) {
        points += 5;
    }

    // ---- yield quality ------------------------------------------------------------------
    if opp.outlier {
        points += 20;
        warnings.push("Data provider flags this APY as a statistical outlier.".into());
    }
    if opp.apy_total > dec!(50) {
        points += 25;
        warnings.push(format!("APY {}% is unusually high; high yields usually compensate for hidden risk.", opp.apy_total.round_dp(1)));
    } else if opp.apy_total > dec!(20) {
        points += 12;
    }
    if let (Some(r), true) = (opp.apy_reward, opp.apy_total > Decimal::ZERO) {
        let pct = r / opp.apy_total * dec!(100);
        if pct > dec!(50) {
            points += 12;
            warnings.push(format!("{}% of the yield comes from incentive tokens, which can end or lose value.", pct.round_dp(0)));
        }
    }
    if let Some(s) = opp.apy_sigma {
        metrics.push(metric("apy_sigma", s.round_dp(3), None));
        if s > dec!(0.5) {
            points += 10;
            warnings.push("APY has been volatile historically.".into());
        }
    }
    if let Some(m) = opp.apy_mean_30d {
        if m > Decimal::ZERO && opp.apy_total > m * dec!(1.5) {
            points += 10;
            warnings.push(format!("Current APY is far above its 30-day mean ({}%); it may not persist.", m.round_dp(2)));
        }
    }
    if opp.observations.is_some_and(|c| c < 30) {
        points += 10;
        warnings.push("Less than 30 data points of history: young or thinly tracked pool.".into());
    }
    if opp.il_risk {
        points += 15;
        warnings.push("Impermanent loss risk applies to this pool.".into());
        recs.push("Prefer single-sided or stable pools if you cannot tolerate impermanent loss.".into());
    }
    if opp.multi_asset_exposure {
        points += 8;
    }
    if !opp.stablecoin {
        points += 8;
        warnings.push("Non-stablecoin position: principal value moves with market prices.".into());
    }

    // ---- chain / protocol-level risk -------------------------------------------------
    // Bridge-heavy / newer L2s carry extra operational risk; mainnet is the baseline.
    if opp.chain_id != 1 {
        points += 4;
    }
    warnings
        .push("Smart-contract risk always applies: ASAM has no audit data for this protocol; review its audits before depositing.".into());
    points += 6;

    // ---- exposure -------------------------------------------------------------------------
    match ctx.portfolio_usd {
        Some(total) if total > Decimal::ZERO => {
            let existing_protocol = ctx.protocol_exposures.get(&opp.protocol.to_lowercase()).copied().unwrap_or_default();
            if existing_protocol > Decimal::ZERO {
                metrics.push(metric("existing_protocol_exposure_usd", existing_protocol.round_dp(2), None));
            }
            let conc = (existing_protocol + ctx.amount_usd) / total * dec!(100);
            metrics.push(metric("protocol_concentration_pct", conc.round_dp(2), Some(lim.max_protocol_exposure_pct.to_string())));
            if conc > lim.max_protocol_exposure_pct {
                blocking.push(format!(
                    "{}% of your portfolio in one protocol exceeds your {}% limit.",
                    conc.round_dp(1),
                    lim.max_protocol_exposure_pct
                ));
            }
            let chain_conc = (ctx.chain_exposure_usd + ctx.amount_usd) / total * dec!(100);
            metrics.push(metric("chain_concentration_pct", chain_conc.round_dp(2), Some(lim.max_chain_exposure_pct.to_string())));
            if chain_conc > lim.max_chain_exposure_pct {
                blocking.push(format!(
                    "{}% of your portfolio on {} would exceed your {}% chain limit.",
                    chain_conc.round_dp(1),
                    opp.chain,
                    lim.max_chain_exposure_pct
                ));
            }
        }
        _ => {
            warnings.push("Portfolio value unavailable (missing prices): concentration limits could not be checked.".into());
            blocking.push("Cannot verify concentration limits without a current portfolio valuation.".into());
        }
    }

    // ---- gas / slippage / data freshness ------------------------------------------------
    match ctx.gas_cost_usd {
        Some(g) => {
            metrics.push(metric("gas_cost_usd", g.round_dp(2), Some(lim.max_gas_usd.to_string())));
            if g > lim.max_gas_usd {
                blocking.push(format!("Estimated gas ${} exceeds your limit ${}.", g.round_dp(2), lim.max_gas_usd));
            }
            if ctx.amount_usd > Decimal::ZERO && g * dec!(100) > ctx.amount_usd * dec!(2) {
                warnings.push(format!(
                    "Gas is {}% of the amount deployed; fees may erase early yield.",
                    (g / ctx.amount_usd * dec!(100)).round_dp(1)
                ));
                points += 6;
            }
        }
        None => warnings.push("Gas cost could not be estimated.".into()),
    }
    if let Some(s) = ctx.slippage_bps {
        metrics.push(metric("slippage_bps", s, Some(lim.max_slippage_bps.to_string())));
        if s > lim.max_slippage_bps {
            blocking.push(format!("Expected slippage {s} bps exceeds your limit {} bps.", lim.max_slippage_bps));
        }
    }
    if let Some(age) = ctx.price_age_secs {
        if age > super::llama::MAX_PRICE_AGE_SECS {
            blocking.push("Price data is stale (>15 minutes); refusing to act on it.".into());
        }
    }

    let score = points.clamp(0, 100) as u32;
    let level = match score {
        0..=24 => RiskLevel::Low,
        25..=49 => RiskLevel::Medium,
        50..=74 => RiskLevel::High,
        _ => RiskLevel::Critical,
    };
    if level > lim.tolerance.max_level() {
        blocking.push(format!("Risk level {level:?} exceeds your {:?} risk tolerance.", lim.tolerance));
    }
    if blocking.is_empty() {
        recs.push("Start with a small test amount and verify the position before scaling up.".into());
    } else {
        recs.push("Resolve the blocking conditions or adjust your limits in Strategy settings (only if you accept the risk).".into());
    }

    RiskAssessment { level, score, warnings, blocking, recommendations: recs, metrics }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn limits() -> Limits {
        Limits {
            tolerance: Tolerance::Balanced,
            max_tx_value_usd: dec!(500),
            max_position_usd: dec!(1000),
            max_protocol_exposure_pct: dec!(25),
            max_chain_exposure_pct: dec!(60),
            max_slippage_bps: 50,
            max_gas_usd: dec!(10),
            min_tvl_usd: dec!(10_000_000),
            allowed_chains: vec![],
            allowed_protocols: vec![],
            emergency_paused: false,
        }
    }
    pub fn safe_pool() -> Opportunity {
        Opportunity {
            pool_id: "p".into(),
            chain_id: 1,
            chain: "Ethereum".into(),
            protocol: "aave-v3".into(),
            symbol: "USDC".into(),
            pool_meta: None,
            tvl_usd: dec!(500_000_000),
            apy_total: dec!(4),
            apy_base: Some(dec!(4)),
            apy_reward: None,
            apy_mean_30d: Some(dec!(4)),
            apy_change_30d_pct_points: None,
            apy_sigma: Some(dec!(0.02)),
            stablecoin: true,
            il_risk: false,
            multi_asset_exposure: false,
            outlier: false,
            observations: Some(900),
            underlying_tokens: vec![],
        }
    }
    pub fn ctx() -> ActionContext {
        ActionContext {
            amount_usd: dec!(100),
            portfolio_usd: Some(dec!(1000)),
            chain_exposure_usd: dec!(0),
            protocol_exposures: Default::default(),
            gas_cost_usd: Some(dec!(1.5)),
            slippage_bps: None,
            price_age_secs: Some(30),
        }
    }

    #[test]
    fn safe_pool_passes() {
        let r = assess(&safe_pool(), &ctx(), &limits());
        assert!(!r.is_blocked(), "{:?}", r.blocking);
        assert_eq!(r.level, RiskLevel::Low);
    }
    #[test]
    fn emergency_pause_blocks() {
        let mut l = limits();
        l.emergency_paused = true;
        assert!(assess(&safe_pool(), &ctx(), &l).is_blocked());
    }
    #[test]
    fn allowlists_enforced() {
        let mut l = limits();
        l.allowed_chains = vec![8453];
        assert!(assess(&safe_pool(), &ctx(), &l).blocking.iter().any(|b| b.contains("allowed chains")));
        let mut l = limits();
        l.allowed_protocols = vec!["compound-v3".into()];
        assert!(assess(&safe_pool(), &ctx(), &l).blocking.iter().any(|b| b.contains("allowed protocols")));
        let mut l = limits();
        l.allowed_protocols = vec!["AAVE-V3".into()]; // case-insensitive
        assert!(!assess(&safe_pool(), &ctx(), &l).is_blocked());
    }
    #[test]
    fn amount_limits_block() {
        let mut c = ctx();
        c.amount_usd = dec!(600);
        c.portfolio_usd = Some(dec!(100000));
        let r = assess(&safe_pool(), &c, &limits());
        assert!(r.blocking.iter().any(|b| b.contains("max transaction")));
    }
    #[test]
    fn concentration_blocks() {
        let mut c = ctx();
        c.amount_usd = dec!(400);
        c.portfolio_usd = Some(dec!(1000));
        let r = assess(&safe_pool(), &c, &limits());
        assert!(r.blocking.iter().any(|b| b.contains("one protocol")));
    }
    #[test]
    fn existing_exposure_to_the_same_protocol_counts_toward_the_limit() {
        // $100 alone is 10% (fine), but $200 already sits in this protocol: (200 + 100) / 1000 = 30% > 25%
        let mut c = ctx();
        c.protocol_exposures.insert(safe_pool().protocol.to_lowercase(), dec!(200));
        let r = assess(&safe_pool(), &c, &limits());
        assert!(r.blocking.iter().any(|b| b.contains("one protocol")), "{:?}", r.blocking);
        // the same exposure in a DIFFERENT protocol must not matter
        let mut c = ctx();
        c.protocol_exposures.insert("some-other-protocol".into(), dec!(900));
        assert!(!assess(&safe_pool(), &c, &limits()).blocking.iter().any(|b| b.contains("one protocol")));
    }

    #[test]
    fn missing_prices_block_instead_of_guessing() {
        let mut c = ctx();
        c.portfolio_usd = None;
        assert!(assess(&safe_pool(), &c, &limits()).is_blocked());
    }
    #[test]
    fn stale_prices_block() {
        let mut c = ctx();
        c.price_age_secs = Some(5000);
        assert!(assess(&safe_pool(), &c, &limits()).blocking.iter().any(|b| b.contains("stale")));
    }
    #[test]
    fn gas_and_slippage_limits() {
        let mut c = ctx();
        c.gas_cost_usd = Some(dec!(50));
        c.slippage_bps = Some(200);
        let r = assess(&safe_pool(), &c, &limits());
        assert!(r.blocking.iter().any(|b| b.contains("gas")) && r.blocking.iter().any(|b| b.contains("slippage")));
    }
    #[test]
    fn risky_pool_exceeds_conservative_tolerance() {
        let mut p = safe_pool();
        p.apy_total = dec!(120);
        p.apy_reward = Some(dec!(100));
        p.il_risk = true;
        p.stablecoin = false;
        p.tvl_usd = dec!(12_000_000);
        p.outlier = true;
        let mut l = limits();
        l.tolerance = Tolerance::Conservative;
        let r = assess(&p, &ctx(), &l);
        assert!(r.level >= RiskLevel::High, "{:?} {}", r.level, r.score);
        assert!(r.is_blocked());
        assert!(r.warnings.len() >= 4);
    }
    #[test]
    fn oversized_position_vs_pool_blocks() {
        let mut p = safe_pool();
        p.tvl_usd = dec!(10_000_000);
        let mut c = ctx();
        c.amount_usd = dec!(400_000);
        c.portfolio_usd = Some(dec!(10_000_000));
        let mut l = limits();
        l.max_tx_value_usd = dec!(1_000_000);
        l.max_position_usd = dec!(1_000_000);
        assert!(assess(&p, &c, &l).blocking.iter().any(|b| b.contains("pool TVL")));
    }
}
